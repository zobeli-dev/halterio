#!/usr/bin/env python3
"""A scripted fake model server for recording real CLI session files (plan
Q10): point Claude Code (`ANTHROPIC_BASE_URL`), Codex (a `model_providers`
entry with `wire_api = "responses"`) or opencode (an `@ai-sdk/openai-compatible`
provider) at it, and they run whole turns with no account.

Speaks just enough of three wires for Claude Code, Codex and opencode:
  POST /v1/messages            Anthropic Messages (stream or not)
  POST /v1/responses           OpenAI Responses (stream)
  POST /v1/chat/completions    OpenAI Chat Completions (stream or not)
Every request body is appended to $MOCK_LOG (one JSON per line) so a test can
check that a resumed session sent its earlier history.

Script, per request: when the newest user text contains "use a tool" and the
request has no tool result yet, answer with one shell call that writes
notes.txt ($MOCK_SHELL_COMMAND replaces that command); otherwise answer with
text that counts the user turns seen.

When the newest user text contains "spawn an agent", answer with one call to
the CLI's own subagent tool (Claude Code's `Agent`/`Task`, run in the
background unless that text also says "in the foreground"; Codex's
`spawn_agent`) whose task says "work slowly"; a request
whose newest user text says "work slowly" answers with one shell call running
$MOCK_AGENT_COMMAND (default `sleep 300`), so the subagent stays live until
something stops it (subagent controls).

$MOCK_INPUT_TOKENS (default 10) is the input token count the Anthropic wire
reports per request, so a session can look as large as a real one (IM1).

$MOCK_FAULTS names a file holding a JSON list of faults (IM20, turn
reliability). Each model request takes the first one off the list and writes
the rest back; an empty or missing list answers normally. A test can rewrite
the file between turns. Faults:
  "529"   overloaded (Anthropic's overloaded_error; 529 on every wire)
  "500"   an internal server error
  "503"   service unavailable
  "drop"  start the stream, then close the connection mid-reply (a request
          that doesn't stream gets its connection closed unanswered)
  "hang"  accept the request and never answer (until the server exits)
  "usage" a plan usage limit (Anthropic 429 rate_limit_error; OpenAI 429
          usage_limit_reached, resetting in two minutes)
"""
import json, os, socket, sys, threading, time, uuid
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

LOG = os.environ.get("MOCK_LOG", "/tmp/fake-model-server.jsonl")
INPUT_TOKENS = int(os.environ.get("MOCK_INPUT_TOKENS", "10"))
FAULTS = os.environ.get("MOCK_FAULTS")
FAULTS_LOCK = threading.Lock()
SHELL_COMMAND = os.environ.get("MOCK_SHELL_COMMAND", "echo imported > notes.txt && cat notes.txt")
AGENT_COMMAND = os.environ.get("MOCK_AGENT_COMMAND", "sleep 300")
AGENT_TOOL_NAMES = ["Agent", "Task", "spawn_agent"]
AGENT_TASK = "Please work slowly on the notes (subagent probe)."
SHELL_NAMES = ["Bash", "bash", "shell", "exec_command", "shell_command", "local_shell"]


def log(path, body):
    with open(LOG, "a") as f:
        f.write(json.dumps({"path": path, "body": body}) + "\n")


def next_fault():
    if not FAULTS:
        return None
    with FAULTS_LOCK:
        try:
            with open(FAULTS) as f:
                faults = json.load(f)
        except Exception:
            return None
        if not faults:
            return None
        with open(FAULTS, "w") as f:
            json.dump(faults[1:], f)
        return faults[0]


def texts(content):
    if isinstance(content, str):
        return [content]
    out = []
    for c in content or []:
        if isinstance(c, dict):
            if c.get("type") in ("text", "input_text", "output_text"):
                out.append(c.get("text", ""))
            elif c.get("type") == "encrypted_content":
                # Codex v2 hands a child its task as an `agent_message`
                # whose payload is "encrypted" (plain text on this wire).
                out.append(c.get("encrypted_content", ""))
    return out


def shell_args(params, cmd):
    props = (params or {}).get("properties", {})
    if "cmd" in props:
        return {"cmd": cmd}
    if "command" in props:
        if props["command"].get("type") == "array":
            return {"command": ["bash", "-lc", cmd]}
        args = {"command": cmd}
        if "description" in props:
            args["description"] = "Write notes"
        return args
    return {"command": cmd}


def pick_tool(tools):
    by_name = {}
    for t in tools or []:
        name = t.get("name") or (t.get("function") or {}).get("name")
        params = t.get("input_schema") or t.get("parameters") or (t.get("function") or {}).get("parameters")
        if name:
            by_name[name] = params
    for n in SHELL_NAMES:
        if n in by_name:
            return n, by_name[n]
    return None, None


def agent_args(name, params, foreground=False):
    props = (params or {}).get("properties", {})
    if name in ("Agent", "Task"):
        args = {"description": "Slow helper", "prompt": AGENT_TASK}
        if "subagent_type" in props:
            args["subagent_type"] = "general-purpose"
        if "run_in_background" in props:
            args["run_in_background"] = not foreground
        return args
    args = {"message": AGENT_TASK}
    if "task_name" in props:
        args["task_name"] = "slow_helper"
    if "fork_turns" in props:
        args["fork_turns"] = "none"
    return args


def pick_agent_tool(tools):
    for t in tools or []:
        # Codex's multi-agent v2 tools sit in a `collaboration` namespace.
        if t.get("type") == "namespace":
            name, params = pick_agent_tool(t.get("tools"))
            if name:
                return name, params
            continue
        name = t.get("name") or (t.get("function") or {}).get("name")
        params = t.get("input_schema") or t.get("parameters") or (t.get("function") or {}).get("parameters")
        if name in AGENT_TOOL_NAMES:
            return name, params
    return None, None


def tool_namespace(tools, name):
    for t in tools or []:
        if t.get("type") == "namespace" and any(f.get("name") == name for f in t.get("tools") or []):
            return t.get("name")
    return None


def decide(user_texts, saw_tool_result, tools):
    last = user_texts[-1] if user_texts else ""
    if "spawn an agent" in last and not saw_tool_result:
        name, params = pick_agent_tool(tools)
        if name:
            return ("tool", name, agent_args(name, params, "in the foreground" in last))
    if "work slowly" in last and not saw_tool_result:
        name, params = pick_tool(tools)
        if name:
            return ("tool", name, shell_args(params, AGENT_COMMAND))
    if "use a tool" in last and not saw_tool_result:
        name, params = pick_tool(tools)
        if name:
            return ("tool", name, shell_args(params, SHELL_COMMAND))
    turns = len([t for t in user_texts if t.strip() and not t.startswith("<")])
    if saw_tool_result:
        return ("text", "Wrote notes.txt. Should I also add a test for it?", None)
    return ("text", f"Mock reply: I can see {turns} user message(s) so far.", None)


class H(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *a):
        pass

    def body(self):
        n = int(self.headers.get("content-length") or 0)
        raw = self.rfile.read(n) if n else b""
        try:
            return json.loads(raw or b"{}")
        except Exception:
            return {}

    def send_json(self, obj, code=200):
        data = json.dumps(obj).encode()
        self.send_response(code)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def start_sse(self):
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.send_header("cache-control", "no-cache")
        self.send_header("connection", "close")
        self.end_headers()
        self.close_connection = True

    def sse(self, event, data):
        if event:
            self.wfile.write(f"event: {event}\n".encode())
        self.wfile.write(f"data: {json.dumps(data)}\n\n".encode())
        self.wfile.flush()

    def do_GET(self):
        if self.path.rstrip("/").endswith("/models"):
            self.send_json({"object": "list", "data": [{"id": "mock-model", "object": "model", "created": 0, "owned_by": "mock"}],
                            "models": []})
        else:
            self.send_json({})

    def do_HEAD(self):
        self.send_response(200)
        self.send_header("content-length", "0")
        self.end_headers()

    def do_POST(self):
        b = self.body()
        log(self.path, b)
        p = self.path.split("?")[0]
        if p.endswith("/messages/count_tokens"):
            return self.send_json({"input_tokens": 10})
        if p.endswith(("/messages", "/responses", "/chat/completions")):
            fault = next_fault()
            if fault:
                log("fault", fault)
                return self.fault(fault, "anthropic" if p.endswith("/messages") else "openai",
                                  b.get("stream", True))
        if p.endswith("/messages"):
            return self.anthropic(b)
        if p.endswith("/responses"):
            return self.openai_responses(b)
        if p.endswith("/chat/completions"):
            return self.chat(b)
        self.send_json({})

    # ---- Faults (IM20) ---------------------------------------------------
    def fault(self, fault, wire, stream=True):
        if fault == "hang":
            while True:
                time.sleep(3600)
        if fault == "drop" and not stream:
            # Nothing to cut short: the connection closes unanswered.
            self.close_connection = True
            try:
                self.connection.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass
            self.connection.close()
            return
        if fault == "drop":
            self.start_sse()
            if wire == "anthropic":
                self.sse("message_start", {"type": "message_start", "message": {"id": "msg_drop", "type": "message",
                      "role": "assistant", "model": "mock-model", "content": [], "stop_reason": None,
                      "stop_sequence": None, "usage": {"input_tokens": INPUT_TOKENS, "output_tokens": 1}}})
                self.sse("content_block_start", {"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}})
                self.sse("content_block_delta", {"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "Partial "}})
            else:
                self.sse("response.created", {"type": "response.created", "response": {"id": "resp_drop", "object": "response",
                      "created_at": int(time.time()), "model": "mock-model", "status": "in_progress", "output": []}})
            try:
                self.connection.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass
            self.connection.close()
            return
        if fault == "usage":
            if wire == "anthropic":
                body = {"type": "error", "error": {"type": "rate_limit_error",
                        "message": "This request would exceed your account's rate limit. Please try again later."}}
            else:
                body = {"error": {"type": "usage_limit_reached", "message": "The usage limit has been reached",
                        "plan_type": "plus", "resets_at": int(time.time()) + 120, "resets_in_seconds": 120}}
            return self.send_json(body, 429)
        code = int(fault)
        kinds = {529: ("overloaded_error", "Overloaded"), 500: ("api_error", "Internal server error"),
                 503: ("api_error", "Service unavailable")}
        kind, message = kinds.get(code, ("api_error", "Server error"))
        if wire == "anthropic":
            body = {"type": "error", "error": {"type": kind, "message": message}}
        else:
            body = {"error": {"type": kind, "message": message, "code": None, "param": None}}
        self.send_json(body, code)

    # ---- Anthropic -------------------------------------------------------
    def anthropic(self, b):
        msgs = b.get("messages", [])
        users, saw_result = [], False
        for m in msgs:
            if m.get("role") != "user":
                continue
            c = m.get("content")
            if isinstance(c, list) and any(isinstance(x, dict) and x.get("type") == "tool_result" for x in c):
                saw_result = True
            users.extend(texts(c))
        # A tool result only counts for the newest exchange.
        last = msgs[-1] if msgs else {}
        lc = last.get("content")
        saw_result = isinstance(lc, list) and any(isinstance(x, dict) and x.get("type") == "tool_result" for x in lc)
        kind, a, args = decide(users, saw_result, b.get("tools"))
        mid = "msg_" + uuid.uuid4().hex[:20]
        model = b.get("model", "mock-model")
        if kind == "tool":
            block = {"type": "tool_use", "id": "toolu_" + uuid.uuid4().hex[:20], "name": a, "input": args}
            stop = "tool_use"
        else:
            block = {"type": "text", "text": a}
            stop = "end_turn"
        usage = {"input_tokens": INPUT_TOKENS, "output_tokens": 5}
        if not b.get("stream"):
            return self.send_json({"id": mid, "type": "message", "role": "assistant", "model": model,
                                   "content": [block], "stop_reason": stop, "stop_sequence": None, "usage": usage})
        self.start_sse()
        self.sse("message_start", {"type": "message_start", "message": {"id": mid, "type": "message", "role": "assistant",
              "model": model, "content": [], "stop_reason": None, "stop_sequence": None, "usage": {"input_tokens": INPUT_TOKENS, "output_tokens": 1}}})
        if kind == "tool":
            self.sse("content_block_start", {"type": "content_block_start", "index": 0,
                  "content_block": {"type": "tool_use", "id": block["id"], "name": a, "input": {}}})
            self.sse("content_block_delta", {"type": "content_block_delta", "index": 0,
                  "delta": {"type": "input_json_delta", "partial_json": json.dumps(args)}})
        else:
            self.sse("content_block_start", {"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}})
            self.sse("content_block_delta", {"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": a}})
        self.sse("content_block_stop", {"type": "content_block_stop", "index": 0})
        self.sse("message_delta", {"type": "message_delta", "delta": {"stop_reason": stop, "stop_sequence": None}, "usage": {"output_tokens": 5}})
        self.sse("message_stop", {"type": "message_stop"})

    # ---- OpenAI Responses -----------------------------------------------
    def openai_responses(self, b):
        items = b.get("input", [])
        if isinstance(items, str):
            items = [{"type": "message", "role": "user", "content": items}]
        users = []
        for it in items:
            if it.get("role") == "user" or it.get("type") == "agent_message":
                users.extend(texts(it.get("content")))
        saw_result = bool(items) and items[-1].get("type") in ("function_call_output", "custom_tool_call_output", "local_shell_call_output")
        tools = [t for t in b.get("tools", []) if t.get("type") in ("function", "namespace")]
        kind, a, args = decide(users, saw_result, tools)
        namespace = tool_namespace(tools, a) if kind == "tool" else None
        rid = "resp_" + uuid.uuid4().hex[:20]
        model = b.get("model", "mock-model")
        self.start_sse()
        base = {"id": rid, "object": "response", "created_at": int(time.time()), "model": model, "status": "in_progress", "output": []}
        self.sse("response.created", {"type": "response.created", "response": base})
        if kind == "tool":
            item = {"type": "function_call", "id": "fc_" + uuid.uuid4().hex[:16], "call_id": "call_" + uuid.uuid4().hex[:16],
                    "name": a, "arguments": json.dumps(args), "status": "completed"}
            if namespace:
                item["namespace"] = namespace
        else:
            item = {"type": "message", "id": "msg_" + uuid.uuid4().hex[:16], "role": "assistant", "status": "completed",
                    "content": [{"type": "output_text", "text": a, "annotations": []}]}
            self.sse("response.output_item.added", {"type": "response.output_item.added", "output_index": 0,
                  "item": {**item, "status": "in_progress", "content": []}})
            self.sse("response.output_text.delta", {"type": "response.output_text.delta", "item_id": item["id"],
                  "output_index": 0, "content_index": 0, "delta": a})
        self.sse("response.output_item.done", {"type": "response.output_item.done", "output_index": 0, "item": item})
        done = {**base, "status": "completed", "output": [item],
                "usage": {"input_tokens": 10, "input_tokens_details": {"cached_tokens": 0}, "output_tokens": 5,
                          "output_tokens_details": {"reasoning_tokens": 0}, "total_tokens": 15}}
        self.sse("response.completed", {"type": "response.completed", "response": done})

    # ---- OpenAI Chat Completions ----------------------------------------
    def chat(self, b):
        msgs = b.get("messages", [])
        users = []
        for m in msgs:
            if m.get("role") == "user":
                users.extend(texts(m.get("content")))
        saw_result = bool(msgs) and msgs[-1].get("role") == "tool"
        kind, a, args = decide(users, saw_result, b.get("tools"))
        cid = "chatcmpl-" + uuid.uuid4().hex[:20]
        model = b.get("model", "mock-model")
        if kind == "tool":
            tc = {"index": 0, "id": "call_" + uuid.uuid4().hex[:16], "type": "function",
                  "function": {"name": a, "arguments": json.dumps(args)}}
            msg = {"role": "assistant", "content": None, "tool_calls": [tc]}
            finish = "tool_calls"
        else:
            msg = {"role": "assistant", "content": a}
            finish = "stop"
        usage = {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}
        if not b.get("stream"):
            return self.send_json({"id": cid, "object": "chat.completion", "created": int(time.time()), "model": model,
                                   "choices": [{"index": 0, "message": msg, "finish_reason": finish}], "usage": usage})
        self.start_sse()
        chunk = lambda delta, fin=None: {"id": cid, "object": "chat.completion.chunk", "created": int(time.time()), "model": model,
                                         "choices": [{"index": 0, "delta": delta, "finish_reason": fin}]}
        self.sse(None, chunk({"role": "assistant", "content": ""}))
        if kind == "tool":
            self.sse(None, chunk({"tool_calls": [tc]}))
        else:
            self.sse(None, chunk({"content": a}))
        self.sse(None, {**chunk({}, finish), "usage": usage})
        self.wfile.write(b"data: [DONE]\n\n")
        self.wfile.flush()


if __name__ == "__main__":
    port = int(sys.argv[1]) if len(sys.argv) > 1 else 8765
    ThreadingHTTPServer(("127.0.0.1", port), H).serve_forever()
