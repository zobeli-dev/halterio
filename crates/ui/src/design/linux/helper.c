#define _GNU_SOURCE
// The Design view's WebKitGTK helper (docs/design/design-canvas.md §3), a
// process of its own beside the browser's. Each design view is a page here
// with an ephemeral web context of its own (nothing persists or is shared),
// the `halterio-design` scheme answered by the app, the helper script in a
// private script world with its message handler, and navigation held to the
// chat's designs. Pages render offscreen; GPUI composites their frames and
// owns all input. Only pixels, helper messages and explicit commands cross
// the pipe.
//
// A page created with a `policy` object is an agent's inline page, which is
// hostile (docs/design/inline-html.md §4.6, §5): strict navigation, no WebRTC
// or speculative connections, no new windows, and its process dies with it. A
// switch that's missing refuses the page, which then never loads.
//
// Packets out: kind (1 byte), page id (u32 LE), length (u32 LE), data.
//   R ready, E failed (text), F frame (w, h, scale, BGRA), A asset request
//   (JSON {req, uri}), M helper message, X external link, C committed URL,
//   L load ("started"/"finished"), J evaluation (JSON), P snapshot and
//   D PDF (token u32 LE, status byte, PNG/PDF or error text), U cursor,
//   K clipboard text, T web process ended.
// Commands in: u32 LE length, then a JSON object with `cmd` and `id`.
#include <errno.h>
#include <glib-unix.h>
#include <glib/gstdio.h>
#include <json-glib/json-glib.h>
#include <signal.h>
#include <stdint.h>
#include <string.h>
#include <unistd.h>
#include <webkit2/webkit2.h>

#define MAX_COMMAND (192 * 1024 * 1024)
#define MAX_DIMENSION 8192
#define MAX_MESSAGE (64 * 1024)
#define SCHEME "halterio-design"
#define WORLD "halterio-design"
#define HANDLER "halterioDesign"

typedef struct {
    guint id;
    gchar *prefix;
    GtkWidget *window;
    WebKitWebView *web;
    WebKitWebContext *context;
    WebKitUserContentManager *content;
    gboolean frames, dirty, loading, load_failed;
    guint width, height;
    double scale, zoom;
    GHashTable *requests;
    guint next_request;
    const char *cursor;
    // An inline page: its URL, and whether a switch it needs was missing.
    gboolean strict, refused;
    gchar *page;
} Page;
static GHashTable *pages;
static GByteArray *input;

static gboolean write_all(const void *data, size_t length) {
    const char *p = data;
    while (length) {
        ssize_t n = write(STDOUT_FILENO, p, length);
        if (n < 0 && errno == EINTR)
            continue;
        if (n <= 0) {
            gtk_main_quit();
            return FALSE;
        }
        p += n;
        length -= n;
    }
    return TRUE;
}
static void send_packet(char kind, guint id, const void *data, guint length) {
    guint32 header[2] = {GUINT32_TO_LE(id), GUINT32_TO_LE(length)};
    if (!write_all(&kind, 1) || !write_all(header, sizeof header))
        return;
    write_all(data, length);
}
static void send_text(char kind, guint id, const char *text) {
    send_packet(kind, id, text, strlen(text));
}
static void send_json(char kind, guint id, JsonBuilder *builder) {
    JsonGenerator *gen = json_generator_new();
    JsonNode *root = json_builder_get_root(builder);
    json_generator_set_root(gen, root);
    gsize length;
    gchar *data = json_generator_to_data(gen, &length);
    send_packet(kind, id, data, length);
    g_free(data);
    json_node_free(root);
    g_object_unref(gen);
    g_object_unref(builder);
}
// A token's reply: the token, a status byte (0 ok, 1 error), then the data.
static void send_reply(char kind, guint id, guint token, gboolean ok, const void *data,
                       gsize length) {
    gsize total = 5 + length;
    guchar *out = g_malloc(total);
    guint32 le = GUINT32_TO_LE(token);
    memcpy(out, &le, 4);
    out[4] = ok ? 0 : 1;
    if (length)
        memcpy(out + 5, data, length);
    send_packet(kind, id, out, total);
    g_free(out);
}
static void send_error(char kind, guint id, guint token, const char *error) {
    send_reply(kind, id, token, FALSE, error, strlen(error));
}

// ---- policy ------------------------------------------------------------------

static gboolean ours(Page *p, const char *uri) {
    return uri && g_ascii_strncasecmp(uri, p->prefix, strlen(p->prefix)) == 0;
}
static gboolean web_link(const char *uri) {
    GUri *u = uri ? g_uri_parse(uri, G_URI_FLAGS_NONE, NULL) : NULL;
    if (!u)
        return FALSE;
    const char *scheme = g_uri_get_scheme(u);
    gboolean ok = scheme && (!strcmp(scheme, "http") || !strcmp(scheme, "https")) &&
                  g_uri_get_host(u) && *g_uri_get_host(u);
    g_uri_unref(u);
    return ok;
}
// What a frame may embed: https and about:blank/srcdoc (as on macOS).
static gboolean embeddable(const char *uri) {
    return uri && (g_str_has_prefix(uri, "https://") || !strcmp(uri, "about:blank") ||
                   !strcmp(uri, "about:srcdoc"));
}
// An inline page's own URL, give or take a query or fragment.
static gboolean page_itself(Page *p, const char *uri) {
    size_t length = strlen(p->page);
    return uri && g_ascii_strncasecmp(uri, p->page, length) == 0 &&
           (!uri[length] || uri[length] == '?' || uri[length] == '#');
}
static gboolean policy(WebKitWebView *web, WebKitPolicyDecision *decision,
                       WebKitPolicyDecisionType type, Page *p) {
    if (type == WEBKIT_POLICY_DECISION_TYPE_RESPONSE) {
        // A file the page can't show isn't downloaded.
        if (!webkit_response_policy_decision_is_mime_type_supported(
                WEBKIT_RESPONSE_POLICY_DECISION(decision))) {
            webkit_policy_decision_ignore(decision);
            return TRUE;
        }
        return FALSE;
    }
    WebKitNavigationAction *action = webkit_navigation_policy_decision_get_navigation_action(
        WEBKIT_NAVIGATION_POLICY_DECISION(decision));
    const char *uri = webkit_uri_request_get_uri(webkit_navigation_action_get_request(action));
    gboolean window = type == WEBKIT_POLICY_DECISION_TYPE_NEW_WINDOW_ACTION;
    gboolean link =
        webkit_navigation_action_get_navigation_type(action) == WEBKIT_NAVIGATION_TYPE_LINK_CLICKED;
    // WebKitGTK doesn't say which frame navigates, and stopping a main frame
    // once its load starts (below) is after the request was made: a leak for
    // a page. Pages have no frames (`frame-src 'none'`), so nothing is let
    // through but the page and a clicked link, which only goes to the app.
    if (p->strict) {
        if (!window && page_itself(p, uri)) {
            webkit_policy_decision_use(decision);
            return TRUE;
        }
        if (web_link(uri) && webkit_navigation_action_is_user_gesture(action) && (window || link))
            send_text('X', p->id, uri);
        webkit_policy_decision_ignore(decision);
        return TRUE;
    }
    if (ours(p, uri) && !window) {
        webkit_policy_decision_use(decision);
        return TRUE;
    }
    // A clicked http(s) link goes to the system browser (if the user just
    // clicked, the app decides); new windows never open.
    if (web_link(uri) && webkit_navigation_action_is_user_gesture(action) && (window || link)) {
        send_text('X', p->id, uri);
        webkit_policy_decision_ignore(decision);
        return TRUE;
    }
    // WebKitGTK doesn't say which frame navigates: what a frame may embed
    // passes here, and the main frame is held to the chat's designs when
    // its load starts (`loaded`).
    if (!window && embeddable(uri)) {
        webkit_policy_decision_use(decision);
        return TRUE;
    }
    webkit_policy_decision_ignore(decision);
    return TRUE;
}
static void loaded(WebKitWebView *web, WebKitLoadEvent event, Page *p) {
    const char *uri = webkit_web_view_get_uri(web);
    switch (event) {
    case WEBKIT_LOAD_STARTED:
    case WEBKIT_LOAD_REDIRECTED:
        if (!ours(p, uri)) {
            webkit_web_view_stop_loading(web);
            return;
        }
        if (event == WEBKIT_LOAD_STARTED) {
            p->loading = TRUE;
            p->load_failed = FALSE;
            send_text('L', p->id, "started");
        }
        break;
    case WEBKIT_LOAD_COMMITTED:
        send_text('C', p->id, uri ? uri : "");
        break;
    case WEBKIT_LOAD_FINISHED:
        if (p->loading && !p->load_failed)
            send_text('L', p->id, "finished");
        p->loading = FALSE;
        break;
    }
}
static gboolean failed(WebKitWebView *web, WebKitLoadEvent event, const char *uri, GError *error,
                       Page *p) {
    p->load_failed = TRUE;
    // A newer load replaced it, or the policy refused it.
    if (g_error_matches(error, WEBKIT_NETWORK_ERROR, WEBKIT_NETWORK_ERROR_CANCELLED) ||
        g_error_matches(error, WEBKIT_POLICY_ERROR,
                        WEBKIT_POLICY_ERROR_FRAME_LOAD_INTERRUPTED_BY_POLICY_CHANGE))
        return TRUE;
    send_text('E', p->id, "This design couldn’t be loaded. Check that the file exists, then reload.");
    return TRUE;
}
static void terminated(WebKitWebView *web, WebKitWebProcessTerminationReason reason, Page *p) {
    send_packet('T', p->id, "", 0);
    send_text('E', p->id, "The design stopped responding. Reload to continue.");
}
// `window.open` on an inline page: never a window.
static GtkWidget *no_window(WebKitWebView *web, WebKitNavigationAction *action, Page *p) {
    return NULL;
}
static gboolean refuse_permission(WebKitWebView *web, WebKitPermissionRequest *request, Page *p) {
    webkit_permission_request_deny(request);
    return TRUE;
}
static gboolean no_menu(WebKitWebView *web, gpointer menu, GdkEvent *event, gpointer hit,
                        Page *p) {
    return TRUE;
}
static gboolean no_dialog(WebKitWebView *web, WebKitScriptDialog *dialog, Page *p) {
    return TRUE;
}
static void download(WebKitWebContext *context, WebKitDownload *item, gpointer unused) {
    webkit_download_cancel(item);
}
static void pointer_target(WebKitWebView *web, WebKitHitTestResult *hit, guint modifiers,
                           Page *p) {
    const char *cursor = webkit_hit_test_result_context_is_link(hit)       ? "pointer"
                         : webkit_hit_test_result_context_is_editable(hit) ? "text"
                                                                            : "default";
    if (cursor != p->cursor) {
        p->cursor = cursor;
        send_text('U', p->id, cursor);
    }
}

// ---- scheme ------------------------------------------------------------------

static void scheme_request(WebKitURISchemeRequest *request, gpointer data) {
    Page *p = data;
    guint req = ++p->next_request;
    g_hash_table_insert(p->requests, GUINT_TO_POINTER(req), g_object_ref(request));
    JsonBuilder *b = json_builder_new();
    json_builder_begin_object(b);
    json_builder_set_member_name(b, "req");
    json_builder_add_int_value(b, req);
    json_builder_set_member_name(b, "uri");
    json_builder_add_string_value(b, webkit_uri_scheme_request_get_uri(request));
    json_builder_end_object(b);
    send_json('A', p->id, b);
}
static double number(JsonObject *o, const char *key) {
    return json_object_has_member(o, key) ? json_object_get_double_member(o, key) : 0;
}
static const char *string(JsonObject *o, const char *key) {
    JsonNode *node = json_object_has_member(o, key) ? json_object_get_member(o, key) : NULL;
    return node && JSON_NODE_HOLDS_VALUE(node) && json_node_get_value_type(node) == G_TYPE_STRING
               ? json_node_get_string(node)
               : "";
}
static void answer(Page *p, JsonObject *o) {
    gpointer key = GUINT_TO_POINTER((guint)number(o, "req"));
    WebKitURISchemeRequest *request = g_hash_table_lookup(p->requests, key);
    if (!request)
        return;
    gsize length = 0;
    const char *encoded = string(o, "data");
    guchar *bytes = *encoded ? g_base64_decode(encoded, &length) : NULL;
    GInputStream *stream = g_memory_input_stream_new_from_data(bytes, length, g_free);
    WebKitURISchemeResponse *response = webkit_uri_scheme_response_new(stream, length);
    guint status = number(o, "status");
    webkit_uri_scheme_response_set_status(response, status, status == 200 ? "OK" : "Not Found");
    webkit_uri_scheme_response_set_content_type(response, string(o, "mime"));
    SoupMessageHeaders *headers = soup_message_headers_new(SOUP_MESSAGE_HEADERS_RESPONSE);
    soup_message_headers_append(headers, "Cache-Control", "no-store");
    // Documents may only connect back to the chat's designs (§3).
    if (*string(o, "csp"))
        soup_message_headers_append(headers, "Content-Security-Policy", string(o, "csp"));
    webkit_uri_scheme_response_set_http_headers(response, headers);
    webkit_uri_scheme_request_finish_with_response(request, response);
    g_object_unref(response);
    g_object_unref(stream);
    g_hash_table_remove(p->requests, key);
}

// ---- helper messages, evaluation, snapshots, PDFs -------------------------------

static void message(WebKitUserContentManager *manager, WebKitJavascriptResult *result, Page *p) {
    JSCValue *value = webkit_javascript_result_get_js_value(result);
    if (!jsc_value_is_string(value))
        return;
    gchar *text = jsc_value_to_string(value);
    if (strlen(text) <= MAX_MESSAGE)
        send_text('M', p->id, text);
    g_free(text);
}

typedef struct {
    guint id, token;
    gchar *path;
} Job;
static Job *job(guint id, guint token) {
    Job *j = g_new0(Job, 1);
    j->id = id;
    j->token = token;
    return j;
}
static void job_free(Job *j) {
    if (j->path) {
        g_unlink(j->path);
        g_free(j->path);
    }
    g_free(j);
}

static void evaluated(GObject *web, GAsyncResult *result, gpointer data) {
    Job *j = data;
    GError *error = NULL;
    JSCValue *v = webkit_web_view_evaluate_javascript_finish(WEBKIT_WEB_VIEW(web), result, &error);
    if (j->token) {
        JsonBuilder *b = json_builder_new();
        json_builder_begin_object(b);
        json_builder_set_member_name(b, "token");
        json_builder_add_int_value(b, j->token);
        if (error) {
            json_builder_set_member_name(b, "error");
            json_builder_add_string_value(b, error->message);
        } else if (v && jsc_value_is_string(v)) {
            gchar *text = jsc_value_to_string(v);
            json_builder_set_member_name(b, "value");
            json_builder_add_string_value(b, text);
            g_free(text);
        }
        json_builder_end_object(b);
        send_json('J', j->id, b);
    }
    g_clear_object(&v);
    g_clear_error(&error);
    job_free(j);
}
static void copied(GObject *web, GAsyncResult *result, gpointer data) {
    Job *j = data;
    JSCValue *v = webkit_web_view_evaluate_javascript_finish(WEBKIT_WEB_VIEW(web), result, NULL);
    if (v && jsc_value_is_string(v)) {
        gchar *text = jsc_value_to_string(v);
        send_text('K', j->id, text);
        g_free(text);
    }
    g_clear_object(&v);
    job_free(j);
}
static cairo_status_t append_png(void *closure, const unsigned char *data, unsigned int length) {
    g_byte_array_append(closure, data, length);
    return CAIRO_STATUS_SUCCESS;
}
static void snapshotted(GObject *web, GAsyncResult *result, gpointer data) {
    Job *j = data;
    GError *error = NULL;
    cairo_surface_t *surface =
        webkit_web_view_get_snapshot_finish(WEBKIT_WEB_VIEW(web), result, &error);
    if (!surface) {
        send_error('P', j->id, j->token, error ? error->message : "The snapshot failed.");
    } else {
        GByteArray *png = g_byte_array_new();
        if (cairo_surface_write_to_png_stream(surface, append_png, png) == CAIRO_STATUS_SUCCESS)
            send_reply('P', j->id, j->token, TRUE, png->data, png->len);
        else
            send_error('P', j->id, j->token, "The snapshot couldn’t be encoded.");
        g_byte_array_unref(png);
        cairo_surface_destroy(surface);
    }
    g_clear_error(&error);
    job_free(j);
}
static void printed(WebKitPrintOperation *operation, Job *j) {
    gchar *bytes = NULL;
    gsize length = 0;
    if (g_file_get_contents(j->path, &bytes, &length, NULL) && length > 4 &&
        !memcmp(bytes, "%PDF", 4))
        send_reply('D', j->id, j->token, TRUE, bytes, length);
    else
        send_error('D', j->id, j->token, "The PDF couldn’t be made.");
    g_free(bytes);
}
static void print_failed(WebKitPrintOperation *operation, GError *error, Job *j) {
    send_error('D', j->id, j->token, error ? error->message : "The PDF couldn’t be made.");
    // `finished` follows; it must not answer again.
    j->token = 0;
}
static void print_finished(WebKitPrintOperation *operation, Job *j) {
    if (j->token)
        printed(operation, j);
    job_free(j);
    g_object_unref(operation);
}
// One page `width`×`height` points, printed to a file through GTK's
// "Print to File" printer.
static void print_pdf(Page *p, guint token, double width, double height) {
    Job *j = job(p->id, token);
    gchar *directory = g_dir_make_tmp("halterio-design-XXXXXX", NULL);
    if (!directory) {
        send_error('D', p->id, token, "No folder for the PDF.");
        job_free(j);
        return;
    }
    j->path = g_build_filename(directory, "design.pdf", NULL);
    g_free(directory);
    gchar *uri = g_filename_to_uri(j->path, NULL, NULL);
    GtkPrintSettings *settings = gtk_print_settings_new();
    gtk_print_settings_set_printer(settings, "Print to File");
    gtk_print_settings_set(settings, GTK_PRINT_SETTINGS_OUTPUT_FILE_FORMAT, "pdf");
    gtk_print_settings_set(settings, GTK_PRINT_SETTINGS_OUTPUT_URI, uri);
    GtkPaperSize *paper =
        gtk_paper_size_new_custom("halterio-design", "Design", width, height, GTK_UNIT_POINTS);
    GtkPageSetup *setup = gtk_page_setup_new();
    gtk_page_setup_set_paper_size(setup, paper);
    gtk_page_setup_set_orientation(setup, GTK_PAGE_ORIENTATION_PORTRAIT);
    gtk_page_setup_set_top_margin(setup, 0, GTK_UNIT_POINTS);
    gtk_page_setup_set_bottom_margin(setup, 0, GTK_UNIT_POINTS);
    gtk_page_setup_set_left_margin(setup, 0, GTK_UNIT_POINTS);
    gtk_page_setup_set_right_margin(setup, 0, GTK_UNIT_POINTS);
    WebKitPrintOperation *operation = webkit_print_operation_new(p->web);
    webkit_print_operation_set_print_settings(operation, settings);
    webkit_print_operation_set_page_setup(operation, setup);
    g_signal_connect(operation, "failed", G_CALLBACK(print_failed), j);
    g_signal_connect(operation, "finished", G_CALLBACK(print_finished), j);
    webkit_print_operation_print(operation);
    g_object_unref(setup);
    gtk_paper_size_free(paper);
    g_object_unref(settings);
    g_free(uri);
}

// ---- pages -------------------------------------------------------------------

static gboolean damaged(GtkWidget *widget, GdkEvent *event, Page *p) {
    p->dirty = TRUE;
    return FALSE;
}
static void finish_request(gpointer data) {
    WebKitURISchemeRequest *request = data;
    GError *error = g_error_new_literal(G_IO_ERROR, G_IO_ERROR_CANCELLED, "closed");
    webkit_uri_scheme_request_finish_error(request, error);
    g_error_free(error);
    g_object_unref(request);
}
// What the CSP doesn't cover, measured on macOS: WebRTC reaches the network
// past it, and `LinkPreconnect` opens a connection for a `<link>` and for any
// click on a link, ahead of the navigation policy. `WebTransportEnabled` is
// what stands behind the CSP for QUIC. FALSE, with the switch in `missing`, if
// one can't be set. This isn't enough to turn pages on here: §7.
static gboolean harden(WebKitSettings *settings, const char **missing) {
    static const char *const required[] = {"LinkPreconnect", "LinkDNSPrefetchEnabled",
                                           "WebTransportEnabled", "SharedWorkerEnabled"};
    static const char *const also[] = {"HTTPEquivEnabled", "LinkPreconnectEarlyHintsEnabled",
                                       "LinkPrefetchEnabled", "SpeculationRulesPrefetchEnabled",
                                       "SpeechSynthesisAPIEnabled"};
    webkit_settings_set_enable_webrtc(settings, FALSE);
    webkit_settings_set_enable_dns_prefetching(settings, FALSE);
    // A row scrolling into view mustn't make a sound.
    webkit_settings_set_media_playback_requires_user_gesture(settings, TRUE);
    if (webkit_settings_get_enable_webrtc(settings)) {
        *missing = "enable-webrtc";
        return FALSE;
    }
    if (webkit_settings_get_enable_dns_prefetching(settings)) {
        *missing = "enable-dns-prefetching";
        return FALSE;
    }
#if WEBKIT_CHECK_VERSION(2, 42, 0)
    WebKitFeatureList *features = webkit_settings_get_all_features();
    gsize count = webkit_feature_list_get_length(features);
    gboolean ok = TRUE;
    for (gsize r = 0; r < G_N_ELEMENTS(required); r++) {
        gboolean off = FALSE;
        for (gsize i = 0; i < count; i++) {
            WebKitFeature *feature = webkit_feature_list_get(features, i);
            if (strcmp(webkit_feature_get_identifier(feature), required[r]))
                continue;
            webkit_settings_set_feature_enabled(settings, feature, FALSE);
            off = !webkit_settings_get_feature_enabled(settings, feature);
        }
        if (!off) {
            *missing = required[r];
            ok = FALSE;
        }
    }
    for (gsize i = 0; i < count; i++) {
        WebKitFeature *feature = webkit_feature_list_get(features, i);
        for (gsize a = 0; a < G_N_ELEMENTS(also); a++)
            if (!strcmp(webkit_feature_get_identifier(feature), also[a]))
                webkit_settings_set_feature_enabled(settings, feature, FALSE);
    }
    webkit_feature_list_unref(features);
    return ok;
#else
    *missing = "WebKitGTK 2.42";
    return FALSE;
#endif
}
static void free_page(gpointer data) {
    Page *p = data;
    g_hash_table_destroy(p->requests);
    g_signal_handlers_disconnect_by_data(p->web, p);
    g_signal_handlers_disconnect_by_data(p->content, p);
    // Freeing a view doesn't stop a spinning page.
    if (p->strict)
        webkit_web_view_terminate_web_process(p->web);
    gtk_widget_destroy(p->window);
    g_object_unref(p->content);
    g_object_unref(p->context);
    g_free(p->prefix);
    g_free(p->page);
    g_free(p);
}
static void new_page(guint id, JsonObject *o) {
    JsonObject *strict =
        json_object_has_member(o, "policy") ? json_object_get_object_member(o, "policy") : NULL;
    Page *p = g_new0(Page, 1);
    p->id = id;
    p->strict = strict != NULL;
    p->page = strict ? g_strdup(string(strict, "page")) : NULL;
    p->prefix = g_strdup_printf("%s://%s/", SCHEME, string(o, "chat"));
    p->width = 800;
    p->height = 600;
    p->scale = 1;
    p->zoom = 1;
    p->requests = g_hash_table_new_full(g_direct_hash, g_direct_equal, NULL, finish_request);
    // Never the browser's profile: nothing persists, nothing is shared.
    p->context = webkit_web_context_new_ephemeral();
    // §5 relies on the OS sandbox as the layer under a page, and on this API
    // it's off unless asked for. The pool is new, so no process exists yet,
    // which is what this needs. It takes bubblewrap at run time.
    if (strict)
        webkit_web_context_set_sandbox_enabled(p->context, TRUE);
    webkit_web_context_register_uri_scheme(p->context, SCHEME, scheme_request, p, NULL);
    WebKitSecurityManager *security = webkit_web_context_get_security_manager(p->context);
    webkit_security_manager_register_uri_scheme_as_secure(security, SCHEME);
    webkit_security_manager_register_uri_scheme_as_cors_enabled(security, SCHEME);
    g_signal_connect(p->context, "download-started", G_CALLBACK(download), NULL);
    p->content = webkit_user_content_manager_new();
    if (strict) {
        // Ahead of every script of the page, in every frame.
        WebKitUserScript *removal =
            webkit_user_script_new(string(strict, "pageScript"), WEBKIT_USER_CONTENT_INJECT_ALL_FRAMES,
                                   WEBKIT_USER_SCRIPT_INJECT_AT_DOCUMENT_START, NULL, NULL);
        webkit_user_content_manager_add_script(p->content, removal);
        webkit_user_script_unref(removal);
        WebKitUserScript *theme = webkit_user_script_new_for_world(
            string(strict, "worldScript"), WEBKIT_USER_CONTENT_INJECT_TOP_FRAME,
            WEBKIT_USER_SCRIPT_INJECT_AT_DOCUMENT_START, WORLD, NULL, NULL);
        webkit_user_content_manager_add_script(p->content, theme);
        webkit_user_script_unref(theme);
    }
    // The helper first, so its relay listener exists before the relay.
    WebKitUserScript *bridge = webkit_user_script_new_for_world(
        string(o, "bridge"), WEBKIT_USER_CONTENT_INJECT_TOP_FRAME,
        WEBKIT_USER_SCRIPT_INJECT_AT_DOCUMENT_START, WORLD, NULL, NULL);
    webkit_user_content_manager_add_script(p->content, bridge);
    webkit_user_script_unref(bridge);
    WebKitUserScript *relay =
        webkit_user_script_new(string(o, "relay"), WEBKIT_USER_CONTENT_INJECT_TOP_FRAME,
                               WEBKIT_USER_SCRIPT_INJECT_AT_DOCUMENT_START, NULL, NULL);
    webkit_user_content_manager_add_script(p->content, relay);
    webkit_user_script_unref(relay);
    g_signal_connect(p->content, "script-message-received::" HANDLER, G_CALLBACK(message), p);
    webkit_user_content_manager_register_script_message_handler_in_world(p->content, HANDLER,
                                                                         WORLD);
    p->web = WEBKIT_WEB_VIEW(g_object_new(WEBKIT_TYPE_WEB_VIEW, "web-context", p->context,
                                          "user-content-manager", p->content, NULL));
    WebKitSettings *settings = webkit_web_view_get_settings(p->web);
    webkit_settings_set_enable_developer_extras(settings, FALSE);
    webkit_settings_set_javascript_can_open_windows_automatically(settings, FALSE);
    if (strict) {
        const char *missing = "";
        if (!harden(settings, &missing)) {
            p->refused = TRUE;
            gchar *error = g_strdup_printf("This WebKitGTK can’t run pages safely: %s.", missing);
            send_text('E', id, error);
            g_free(error);
        }
        g_signal_connect(p->web, "create", G_CALLBACK(no_window), p);
    }
    p->window = gtk_offscreen_window_new();
    gtk_container_add(GTK_CONTAINER(p->window), GTK_WIDGET(p->web));
    gtk_window_set_default_size(GTK_WINDOW(p->window), p->width, p->height);
    g_signal_connect(p->window, "damage-event", G_CALLBACK(damaged), p);
    g_signal_connect(p->web, "load-changed", G_CALLBACK(loaded), p);
    g_signal_connect(p->web, "load-failed", G_CALLBACK(failed), p);
    g_signal_connect(p->web, "web-process-terminated", G_CALLBACK(terminated), p);
    g_signal_connect(p->web, "decide-policy", G_CALLBACK(policy), p);
    g_signal_connect(p->web, "permission-request", G_CALLBACK(refuse_permission), p);
    g_signal_connect(p->web, "context-menu", G_CALLBACK(no_menu), p);
    g_signal_connect(p->web, "show-option-menu", G_CALLBACK(no_menu), p);
    g_signal_connect(p->web, "script-dialog", G_CALLBACK(no_dialog), p);
    g_signal_connect(p->web, "mouse-target-changed", G_CALLBACK(pointer_target), p);
    // Hidden until a frame is wanted (on screen, laid out off screen, or
    // captured): a hidden page is throttled.
    gtk_widget_show(GTK_WIDGET(p->web));
    gtk_widget_realize(p->window);
    g_hash_table_insert(pages, GUINT_TO_POINTER(id), p);
}
static gboolean render_frames(gpointer unused) {
    GHashTableIter it;
    gpointer value;
    g_hash_table_iter_init(&it, pages);
    while (g_hash_table_iter_next(&it, NULL, &value)) {
        Page *p = value;
        if (!p->frames || !p->dirty)
            continue;
        p->dirty = FALSE;
        GdkPixbuf *pix = gtk_offscreen_window_get_pixbuf(GTK_OFFSCREEN_WINDOW(p->window));
        if (!pix)
            continue;
        guint w = gdk_pixbuf_get_width(pix), h = gdk_pixbuf_get_height(pix),
              channels = gdk_pixbuf_get_n_channels(pix), stride = gdk_pixbuf_get_rowstride(pix);
        const guchar *src = gdk_pixbuf_read_pixels(pix);
        if (w > MAX_DIMENSION || h > MAX_DIMENSION || w != p->width || h != p->height) {
            p->dirty = w != p->width || h != p->height;
            g_object_unref(pix);
            continue;
        }
        guint length = 12 + w * h * 4;
        guchar *out = g_malloc(length);
        ((guint32 *)out)[0] = GUINT32_TO_LE(w);
        ((guint32 *)out)[1] = GUINT32_TO_LE(h);
        float scale = p->scale;
        guint32 scale_bits;
        memcpy(&scale_bits, &scale, 4);
        ((guint32 *)out)[2] = GUINT32_TO_LE(scale_bits);
        for (guint y = 0; y < h; y++)
            for (guint x = 0; x < w; x++) {
                const guchar *s = src + y * stride + x * channels;
                guchar *d = out + 12 + (y * w + x) * 4;
                // GPUI's image atlas uses BGRA byte order.
                d[0] = s[2];
                d[1] = s[1];
                d[2] = s[0];
                d[3] = channels == 4 ? s[3] : 255;
            }
        send_packet('F', p->id, out, length);
        g_free(out);
        g_object_unref(pix);
    }
    return G_SOURCE_CONTINUE;
}
static void input_event(Page *p, JsonObject *o, const char *command) {
    GdkEventType type = !strcmp(command, "move")       ? GDK_MOTION_NOTIFY
                        : !strcmp(command, "down")     ? GDK_BUTTON_PRESS
                        : !strcmp(command, "up")       ? GDK_BUTTON_RELEASE
                        : !strcmp(command, "scroll")   ? GDK_SCROLL
                        : !strcmp(command, "key_down") ? GDK_KEY_PRESS
                        : !strcmp(command, "key_up")   ? GDK_KEY_RELEASE
                                                       : GDK_NOTHING;
    GdkWindow *window = gtk_widget_get_window(GTK_WIDGET(p->web));
    if (type == GDK_NOTHING || !window)
        return;
    GdkEvent *e = gdk_event_new(type);
    e->any.window = g_object_ref(window);
    e->any.send_event = TRUE;
    GdkSeat *seat = gdk_display_get_default_seat(gdk_window_get_display(window));
    gboolean key = type == GDK_KEY_PRESS || type == GDK_KEY_RELEASE;
    if (seat)
        gdk_event_set_device(e, key ? gdk_seat_get_keyboard(seat) : gdk_seat_get_pointer(seat));
    guint32 time = (guint32)(g_get_monotonic_time() / 1000);
    guint mods = number(o, "mods");
    double x = number(o, "x") * p->scale, y = number(o, "y") * p->scale;
    if (type == GDK_MOTION_NOTIFY) {
        e->motion.time = time;
        e->motion.x = x;
        e->motion.y = y;
        e->motion.state = mods;
    } else if (type == GDK_SCROLL) {
        e->scroll.time = time;
        e->scroll.x = x;
        e->scroll.y = y;
        e->scroll.state = mods;
        e->scroll.direction = GDK_SCROLL_SMOOTH;
        e->scroll.delta_x = number(o, "dx");
        e->scroll.delta_y = number(o, "dy");
    } else if (key) {
        e->key.time = time;
        e->key.state = mods;
        e->key.keyval = gdk_keyval_from_name(string(o, "key"));
        if (e->key.keyval == GDK_KEY_VoidSymbol) {
            gunichar u = g_utf8_get_char_validated(string(o, "key"), -1);
            if (u != (gunichar)-1 && u != (gunichar)-2)
                e->key.keyval = gdk_unicode_to_keyval(u);
        }
        e->key.string = g_strdup(string(o, "text"));
        e->key.length = strlen(e->key.string);
        GdkKeymapKey *keys = NULL;
        gint count = 0;
        if (gdk_keymap_get_entries_for_keyval(
                gdk_keymap_get_for_display(gdk_window_get_display(window)), e->key.keyval, &keys,
                &count) &&
            count) {
            e->key.hardware_keycode = keys[0].keycode;
            e->key.group = keys[0].group;
        }
        g_free(keys);
    } else {
        e->button.time = time;
        e->button.x = x;
        e->button.y = y;
        e->button.state = mods;
        e->button.button = number(o, "button");
        if (type == GDK_BUTTON_PRESS)
            gtk_widget_grab_focus(GTK_WIDGET(p->web));
    }
    gtk_widget_event(GTK_WIDGET(p->web), e);
    gdk_event_free(e);
}
static void apply_size(Page *p) {
    webkit_web_view_set_zoom_level(p->web, p->scale * p->zoom);
    gtk_window_set_default_size(GTK_WINDOW(p->window), p->width, p->height);
    gtk_widget_set_size_request(GTK_WIDGET(p->web), p->width, p->height);
    gtk_window_resize(GTK_WINDOW(p->window), p->width, p->height);
    gtk_widget_queue_resize(p->window);
    p->dirty = TRUE;
}

static void command(JsonObject *o) {
    guint id = number(o, "id");
    const char *cmd = string(o, "cmd");
    Page *p = g_hash_table_lookup(pages, GUINT_TO_POINTER(id));
    if (!strcmp(cmd, "create")) {
        if (!p)
            new_page(id, o);
        return;
    }
    if (!p)
        return;
    if (!strcmp(cmd, "close"))
        g_hash_table_remove(pages, GUINT_TO_POINTER(id));
    else if (!strcmp(cmd, "load")) {
        const char *url = string(o, "url");
        if (!p->refused && (p->strict ? page_itself(p, url) : ours(p, url)))
            webkit_web_view_load_uri(p->web, url);
    } else if (!strcmp(cmd, "reload")) {
        if (!p->refused)
            webkit_web_view_reload(p->web);
    } else if (!strcmp(cmd, "kill"))
        // SIGKILL under the hood, so a spinning page can't refuse it.
        webkit_web_view_terminate_web_process(p->web);
    else if (!strcmp(cmd, "asset"))
        answer(p, o);
    else if (!strcmp(cmd, "resize")) {
        p->width = CLAMP(number(o, "width"), 1, MAX_DIMENSION);
        p->height = CLAMP(number(o, "height"), 1, MAX_DIMENSION);
        p->scale = CLAMP(number(o, "scale"), 0.5, 4);
        p->zoom = CLAMP(number(o, "zoom"), 0.05, 4);
        apply_size(p);
    } else if (!strcmp(cmd, "visible")) {
        gboolean render = number(o, "render") != 0;
        p->frames = number(o, "frames") != 0;
        if (render) {
            gtk_widget_show(p->window);
            p->dirty = TRUE;
        } else
            gtk_widget_hide(p->window);
    } else if (!strcmp(cmd, "eval"))
        // The helper's private world.
        webkit_web_view_evaluate_javascript(p->web, string(o, "script"), -1, WORLD, NULL, NULL,
                                            evaluated, job(id, number(o, "token")));
    else if (!strcmp(cmd, "snapshot"))
        webkit_web_view_get_snapshot(p->web,
                                     number(o, "full") != 0 ? WEBKIT_SNAPSHOT_REGION_FULL_DOCUMENT
                                                            : WEBKIT_SNAPSHOT_REGION_VISIBLE,
                                     WEBKIT_SNAPSHOT_OPTIONS_NONE, NULL, snapshotted,
                                     job(id, number(o, "token")));
    else if (!strcmp(cmd, "pdf"))
        print_pdf(p, number(o, "token"), number(o, "width"), number(o, "height"));
    else if (!strcmp(cmd, "text"))
        webkit_web_view_execute_editing_command_with_argument(p->web, "InsertText",
                                                              string(o, "text"));
    else if (!strcmp(cmd, "copy") || !strcmp(cmd, "cut")) {
        const char *script =
            !strcmp(cmd, "cut")
                ? "(()=>{let e=document.activeElement;let s=e&&typeof e.selectionStart==='number'?"
                  "e.value.slice(e.selectionStart,e.selectionEnd):String(getSelection());"
                  "if(s)document.execCommand('delete');return s})()"
                : "(()=>{let e=document.activeElement;return e&&typeof e.selectionStart==='number'"
                  "?e.value.slice(e.selectionStart,e.selectionEnd):String(getSelection())})()";
        webkit_web_view_evaluate_javascript(p->web, script, -1, NULL, NULL, NULL, copied,
                                            job(id, 0));
    } else
        input_event(p, o, cmd);
}
static gboolean read_commands(gint fd, GIOCondition condition, gpointer unused) {
    guint8 bytes[65536];
    ssize_t n = read(fd, bytes, sizeof bytes);
    if (n <= 0) {
        gtk_main_quit();
        return G_SOURCE_REMOVE;
    }
    g_byte_array_append(input, bytes, n);
    while (input->len >= 4) {
        guint32 length;
        memcpy(&length, input->data, 4);
        length = GUINT32_FROM_LE(length);
        if (length > MAX_COMMAND) {
            gtk_main_quit();
            return G_SOURCE_REMOVE;
        }
        if (input->len < 4 + length)
            break;
        JsonParser *parser = json_parser_new();
        if (json_parser_load_from_data(parser, (char *)input->data + 4, length, NULL)) {
            JsonNode *root = json_parser_get_root(parser);
            if (JSON_NODE_HOLDS_OBJECT(root))
                command(json_node_get_object(root));
        }
        g_object_unref(parser);
        g_byte_array_remove_range(input, 0, length + 4);
    }
    return G_SOURCE_CONTINUE;
}

int main(int argc, char **argv) {
    signal(SIGPIPE, SIG_IGN);
    umask(0077);
    // Offscreen GTK surfaces need CPU-addressable frames, never native GL child windows.
    g_setenv("WEBKIT_DISABLE_DMABUF_RENDERER", "1", TRUE);
    g_setenv("GDK_SCALE", "1", TRUE);
    g_setenv("GDK_DPI_SCALE", "1", TRUE);
    if (!gtk_init_check(&argc, &argv)) {
        send_text('E', 0, "Couldn’t connect WebKitGTK to the display.");
        return 1;
    }
    pages = g_hash_table_new_full(g_direct_hash, g_direct_equal, NULL, free_page);
    input = g_byte_array_new();
    send_packet('R', 0, "", 0);
    g_unix_fd_add(STDIN_FILENO, G_IO_IN | G_IO_HUP | G_IO_ERR, read_commands, NULL);
    g_timeout_add(16, render_frames, NULL);
    gtk_main();
    g_hash_table_destroy(pages);
    g_byte_array_unref(input);
    return 0;
}
