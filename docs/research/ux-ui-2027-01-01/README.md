# Halterio UX and UI audit

1 January 2027 · Desktop, iPhone, iPad, Android and the web app · Baseline `e336d61`

[Browse 61 captures by task and platform](index.html). Open the gallery locally and select any image to inspect the original.

**The highest-risk failures happened when someone needed to intervene.** A plan could be submitted without seeing its preview. Desktop shelves could hide the session that needed attention. On a phone-sized web view the Stop button could fall below the bottom edge. On mobile, a quick approval could select a wider scope than its label suggested.

We addressed **19 findings** (nine P1, nine P2 and one P3) on `ux/cross-platform-audit`. The fixes keep actions in reach, make the scope of a decision readable and give people a way back when a search misses. The navigation model, status colors and host permission rules stay in place.

| Before · 390 × 366 CSS pixels | After · same running session |
| --- | --- |
| [![The queued messages fill the available space and only the top of the reply box is visible.](images/web-reply-before.png)](images/web-reply-before.png) | [![The reply field and Stop button are visible below the scrollable progress area.](images/web-reply-after.png)](images/web-reply-after.png) |

## Review by platform

| Client | Tasks to try first | Visual checks |
| --- | --- | --- |
| Desktop | Open every shelf at the minimum window size, read the end of a proposed plan, then retry a failed turn. | [Sidebar](index.html#desktop) · [Plan preview](index.html#desktop-plan) · [Retry](index.html#desktop-retry) · [Written answer](index.html#desktop-answer) |
| iPhone and iPad | Compare the scope of each approval. Review a plan, go back, then correct a failed answer with the keyboard open. | [Split view](index.html#ipad-approval) · [Session details](index.html#ipad-target) · [Plan](index.html#ios-plan) · [Retry](index.html#ios-answer) · [Access](index.html#ios-access) |
| Android | Check the access setting at 175% text size. Answer a two-choice request, then search beyond the visible crew. | [Composer](index.html#android-composer) · [Choices](index.html#android-request) · [Tablet retry](index.html#android-tablet-answer) · [Session details](index.html#android-tablet-target) · [Search](index.html#android-search) · [Access](index.html#android-access) |
| Web | Find a session with both shelves open. Stop a running turn in a short window and move between a dialog, menu and draft using the keyboard. | [Session list](index.html#web-shelves) · [Stop](index.html#web-reply) · [Focus](index.html#web-focus) · [Answer](index.html#web-answer) |

## How to read the findings

- **P1** means an action was inaccessible, could affect the wrong target or could be taken without enough information.
- **P2** means a workflow gave misleading feedback, hid relevant work or required an avoidable workaround.
- **P3** means a visual inconsistency made a familiar state harder to recognize.

These priorities reflect impact in the reproduced scenarios. We have no usage data here to estimate how often they occur. Each finding below has a change on the branch. Line numbers refer to the baseline. The links open the corresponding files on this branch.

## 1. Keep the work and the decision in view

### P1 · The session list could disappear on desktop and web

Open Working, Snoozed and Settled in the minimum 640 × 480 desktop window. The shelves claimed more than the available height. Active sessions and the footer vanished. On the web, opening Snoozed and Settled underneath the Hive left just the list's bottom padding in two of the three sizes below.

The desktop reserves space for the main list and lets the lower section scroll. A fade signals additional rows. The web sidebar reserves room for a header and a session, then lets the column scroll to the footer on short screens. Opening a shelf, navigating the remaining sessions and reaching the bottom were checked separately.

| Web viewport | List height before | List height after |
| --- | ---: | ---: |
| 390 × 844 | 12 px | 240 px |
| 1280 × 590 | 12 px | 166 px |
| 1366 × 768 | 43 px | 219 px |

Measurements are the Chromium `.sb-list` client height including 12 px of bottom padding. They describe the same demo workspace with both shelves open.

[Desktop before](images/desktop-before.png) · [After](images/desktop-after.png) · [Scrolled to the bottom](images/desktop-after-scroll.png) · [Phone web before](images/web-shelves-before.png) · [After](images/web-shelves-after.png)

Source locations include [shell.rs:11484](../../../crates/ui/src/shell.rs), [spaces.rs:2315](../../../crates/ui/src/shell/spaces.rs) and [sidebar.css:172,543](../../../apps/web/src/ui/sidebar/sidebar.css). The desktop sizing logic lives in [sidebar_shelf.rs](../../../crates/ui/src/shell/sidebar_shelf.rs).

### P1 · A plan asked for approval without rendering its preview

In the desktop question fixture, the text referred to a preview. The renderer built the preview but left it out of the panel. Submit looked disabled with no answer, yet Enter could still advance. That combination made an informed decision difficult.

The options and the selected preview now scroll together above the answer and Submit. Page Up, Page Down, the wheel and the scrollbar reach long plans. Choosing a preview keeps the question open for review. The click and Enter paths reject blank or whitespace-only answers unless a choice exists. A multiline editor still permits an intentionally empty document. A test checks what the app actually sends.

[Before](images/desktop-plan-before.png) · [After](images/desktop-plan-after.png) · [After selecting and paging down](images/desktop-plan-read.png)

See [composer.rs:10910,11198,11321](../../../crates/ui/src/composer.rs), [question_scroll.rs](../../../crates/ui/src/composer/question_scroll.rs) and [the interaction tests](../../../crates/ui/src/composer/question_fork_tests.rs).

### P1 · A choice could send an unintended answer

In a desktop question with a single choice, picking an option started a 220 ms timer. If you typed into the field before it fired, the app could send the unfinished text. A quick Next could submit the following page’s prefilled answer. A quick Back could take you forward again. On the web, typing “Keep it local.” and picking Redis jumped to the next page without explaining which answer would win. A live send failure could also replace the whole form with a new one.

The timer now stops when you edit the answer or move between questions. The panel explains when text takes precedence. Clearing it restores the choices. An empty standalone editor can still return an empty document. A rejected submission keeps the answer available while the same question remains open. Ordinary chat drafts stay separate.

[Desktop written answer](images/desktop-answer.png) · [Web before](images/web-answer-before.png) · [After](images/web-answer-after.png) · [Retry after a disconnect](images/web-answer-retry.png)

We reproduced the desktop failures in [GPUI tests](../../../crates/ui/src/composer/question_fork_tests.rs). All three browser engines advanced unexpectedly before the change. Afterward, each browser sent different written answers to two local computers. Each reply contained the intended text and both selected labels, including after reloading and switching sessions.

See [composer.rs:10900–10968](../../../crates/ui/src/composer.rs), [QuestionPanel.tsx:49,112](../../../apps/web/src/ui/composer/QuestionPanel.tsx), [Composer.tsx:150](../../../apps/web/src/ui/composer/Composer.tsx) and [logic.ts:1002,1027](../../../apps/web/src/ui/composer/logic.ts).

### P1 · Permission choices lost their meaning at large text sizes

In a narrow iPad column the approval row could read “De…”, “O…” and “All…”. The session-wide alternative was also cut off in the conversation. These controls have different consequences. On both mobile platforms, layout now follows the measured label widths. Choices move to their own lines when necessary, command text can be reviewed and longer requests can scroll. Where a session-wide choice exists, its label reads **Allow for session**.

[Before the iPad layout pass](images/ipad-approval-before.png) · [After](images/ipad-approval-after.png) · [With the Hive open](images/ipad-crew-after.png)

Compare the iOS [row:155](../../../apps/ios/Halterio/Screens/Threads/ThreadRow.swift) and [dock:82](../../../apps/ios/Halterio/Screens/Thread/ThreadDock.swift) with the Android [row:192](../../../apps/android/app/src/main/java/dev/halterio/android/screens/ThreadRow.kt) and [dock:178](../../../apps/android/app/src/main/java/dev/halterio/android/screens/ThreadDock.kt).

### P1 · The phone could offer the wrong approval

The host can ask for one-time approval with just Yes and No. Both apps offered **Allow for session** in that case, then fell back to the one-time label. The reverse was possible too. With “Allow for this thread” first in the list, **Allow** could select that broader option. Ordinary Yes/No questions also looked like permission requests.

Both apps now match the scope to the host’s actual labels. A poll keeps its original wording. A request with extra conditions or custom choices keeps all its choices. Only an unambiguous permission gets shortcuts. A clipped session row opens the full request, and the notification opens long or multiline prompts for review. A short approval never offers session access from a notification.

[Two choices on Android](images/android-permission.png) · [Shared test inputs](../../../apps/ios/HalterioTests/Fixtures/input-requests.json) · [Host approval questions](../../../crates/harness/src/codex/mod.rs)

See [LiveMapping.swift:193,215](../../../apps/ios/Halterio/Link/LiveMapping.swift) and [LiveMapping.kt:199,220](../../../apps/android/app/src/main/java/dev/halterio/android/link/LiveMapping.kt), with the scope checks in [Swift](../../../apps/ios/Halterio/Model/RequestQuestion.swift) and [Kotlin](../../../apps/android/app/src/main/java/dev/halterio/android/model/RequestQuestion.kt).

### P1 · Mobile answers could lose questions or disappear on a failed send

The apps kept only the first question, dropped option descriptions and plan previews, and sent one label. Typing into the suggested reply box sent a chat message instead of answering the request. The pending card disappeared before the computer had accepted the command. An offline user could think the agent had resumed.

**Review and answer** now walks through every question, showing its descriptions, previews, selections and editable text. Back retains previous answers. A typed answer takes precedence for that question, with an explanation above the field. The chat draft stays separate. The apps send the original question IDs and answers together, check the request is current and disable duplicate submission. They keep the card until the computer accepts the command and retain the answers on failure.

[Plan on iPhone](images/ios-question-plan.png) · [Plan on iPad](images/ipad-question-plan.png) · [Multiple selections on Android](images/android-question-checks.png) · [Retry on iPhone](images/ios-answer-retry.png)

We opened the same question on two signed-in phones, made different selections, then sent the Android answer. The iPhone closed its form as soon as the answer arrived. [Android transcript](images/android-answered-live.png) · [iPhone transcript](images/ios-answered-live.png) · [Side by side](index.html#mobile-live)

A second check with the software keyboard open caught a clipped warning while correcting a failed answer. [Before the keyboard adjustment](images/ios-answer-before.png) · [After](images/ios-answer-after.png)

Compare the original send paths in [Workspace.swift:235](../../../apps/ios/Halterio/Model/Workspace.swift) and [Workspace.kt:460](../../../apps/android/app/src/main/java/dev/halterio/android/model/Workspace.kt) with [request delivery](../../../apps/ios/Halterio/Model/RequestDelivery.swift), the [iOS sheet](../../../apps/ios/Halterio/Screens/Thread/RequestAnswerSheet.swift) and [Android review](../../../apps/android/app/src/main/java/dev/halterio/android/screens/QuestionReview.kt).

### P2 · Tablet dialogs hid the answer after a failed send

We tried the new Android answer form at 200% text size in an 800 × 960 dp window. The test reserved 400 dp for the keyboard. When submission failed, the footer covered the lower half of “Unit first.” The accessibility tree also combined several separate labels with the tap target for dismissing the dialog. The retry message had the bounds of the entire window.

Short pages now use smaller vertical gaps, and a failure brings the written answer back into view. The heading, override hint and error each keep their own meaning. A tap inside the dialog keeps it open. A tap outside still closes it. We verified that the submitted value stayed the same on retry.

[Before](images/android-tablet-answer-before.png) · [After](images/android-tablet-answer-after.png) · [At 320 × 360 dp](images/android-short.png) · [Compare with keyboard space marked](index.html#android-tablet-answer)

These images come from Compose tests with native graphics. The extra space in the tablet renders is the simulated keyboard inset. See [PickerScreen.kt:156](../../../apps/android/app/src/main/java/dev/halterio/android/design/PickerScreen.kt), [QuestionReview.kt](../../../apps/android/app/src/main/java/dev/halterio/android/screens/QuestionReview.kt) and [the window and touch checks](../../../apps/android/app/src/test/java/dev/halterio/android/NavigationTests.kt).

### P1 · Stop and account recovery could sit outside the web viewport

With a running turn, a to-do list and two queued messages, shrinking the browser to 390 × 366 put Stop at y = 409–437. It now sits at y = 297–325. The trays above the reply field scroll. Questions, attachments, queued edits, model selection and command or file suggestions were also checked at short heights. Failed session creation keeps the draft. A failed send keeps the message and a reachable Retry.

The 320 × 300 workspace chooser also trapped **Use a different account** below the fold. It now scrolls fully into view, with a 44 px target. See the [workspace chooser before](images/web-account-before.png) and [after](images/web-account-after.png).

The affected layouts were [composer.css:3,866,1424](../../../apps/web/src/ui/composer/composer.css), [Pill.tsx:399](../../../apps/web/src/ui/composer/Pill.tsx), [SignedOut.tsx:88](../../../apps/web/src/app/SignedOut.tsx) and [shell.css:242](../../../apps/web/src/app/shell.css).

### P1 · Tapping More could act on the adjacent session

On touch web, 44 px targets sat in compact rows only 29 px high. A tap just below the center of one menu reached the next session. Even full rows let the menu extend 9 px above the row. The virtual layout now reserves at least 44 px for each compact row, child and group heading. Full rows center More in a separate column. When needed, a separate line holds side chats and the pull request. WebKit's overlay scrollbar has its own clearance.

The browser test checks the center and eight surrounding points for each target, then opens and closes side chats. It also checks the menu on an expanded shelf. See [model.ts:84,181](../../../apps/web/src/ui/sidebar/model.ts), [Rows.tsx](../../../apps/web/src/ui/sidebar/Rows.tsx) and [the interaction checks](../../../scripts/web/ux-smoke.mjs).

### P2 · A signed-in phone appeared to have unlimited access

Open a computer reached through the Halterio account. The detail page said the phone could do everything and offered a switch for changing sandbox use. On a personal computer the defaults actually allow Observe, Drive, Review and Cloud. A new phone needs a separate grant for Workspace, Terminal or Admin. Scrolling to the permissions also moved the computer's name off screen.

Both apps now ask the computer for this connection’s permissions and keep its name in the header as you scroll. They explain how to change a read-only setting. Without a current list they mark saved pairing permissions and account defaults separately, and a confirmed answer on Workspace or Cloud takes priority over an estimate. A late reply to an access check cannot overwrite permissions after reconnecting. The host still makes every access decision.

[Before on iPhone](images/ios-access-before.png) · [Account defaults](images/ios-access-after.png) · [Confirmed by a local computer](images/ios-access-reported.png)

[Before on Android](images/android-access-before.png) · [Account defaults](images/android-access-after.png) · [Confirmed by the same computer](images/android-access-reported.png)

The initial assumptions appear in [LiveBackend.swift:1305](../../../apps/ios/Halterio/Link/LiveBackend.swift), [ComputersScreen.swift:372,378](../../../apps/ios/Halterio/Screens/Computers/ComputersScreen.swift), [LiveBackend.kt:1678](../../../apps/android/app/src/main/java/dev/halterio/android/link/LiveBackend.kt) and [ComputersScreen.kt:427,431](../../../apps/android/app/src/main/java/dev/halterio/android/screens/ComputersScreen.kt). Compare [the account defaults](../../../crates/remote/src/account.rs), [the optional reply field](../../../crates/remote/src/scoped.rs) and how [iOS](../../../apps/ios/Halterio/Model/PhoneAccess.swift) and [Android](../../../apps/android/app/src/main/java/dev/halterio/android/link/HostAccess.kt) interpret it.

### P2 · Retry controls covered the failure message

At a 330 px desktop conversation width and the largest UI font, **Dismiss** and **Retry now** overlapped the reason for the failure. The countdown had the same problem with Cancel. The explanation now wraps above the actions when the row is too narrow. The queue stays visible and the tests check both retry and cancellation.

[Before](images/desktop-retry-before.png) · [After the final retry](images/desktop-retry-after.png) · [Countdown with a queued message](images/desktop-countdown.png) · [turn_retry.rs:199–219](../../../crates/ui/src/turn_retry.rs)

## 2. Get to the right session

### P1 · Enter could choose an unintended result

Type `orchid` in a project picker with no matching project and press Enter. Both desktop and web could start creating a project. Search now opens a real match by default. The other actions remain available through an explicit selection. On desktop, replacing a message query or changing workspaces also removes the old hits while the next search is pending. Web file suggestions stop offering the preceding query's files.

[Desktop project search](images/desktop-project.png) · [Web project search](images/web-project.png) · [spaces.rs:4081](../../../crates/ui/src/shell/spaces.rs) · [message_search.rs:20,157](../../../crates/ui/src/shell/command_palette/message_search.rs) · [command_palette.rs:88,1635](../../../crates/ui/src/shell/command_palette.rs) · [pickers.tsx:94,141](../../../apps/web/src/ui/new-session/pickers.tsx) · [Pill.tsx:238](../../../apps/web/src/ui/composer/Pill.tsx)

### P2 · Session rows could hide the project and computer

In the narrow sidebar on an iPad, the request for permission to install a package showed “web-…” with no readable computer name. Android showed a project icon and two ellipses. When two computers share a project, that makes the destination hard to confirm before choosing Allow.

Both apps measure the names and status together. Short labels still fit in one line. The computer or the status moves below when space runs out. Relayed sessions keep the name of the Cloud computer or WSL distribution running the work. Very long names can still truncate. We checked the expanded approval row, side-chat counts, the compact layout and the action that opens the session.

[iPad before](images/ipad-target-previous.png) · [iPad after](images/ipad-approval-after.png) · [Standard text](images/ipad-target-regular.png) · [Android before](images/android-tablet-target-before.png) · [Android after](images/android-tablet-target-after.png)

See [ThreadRow.swift:27,39](../../../apps/ios/Halterio/Screens/Threads/ThreadRow.swift), [ThreadRow.kt:107,124](../../../apps/android/app/src/main/java/dev/halterio/android/screens/ThreadRow.kt) and the [iPad split view test](../../../apps/ios/HalterioUITests/SplitLayoutTests.swift).

### P2 · Search missed work behind “more” and contradicted visible results

On the web, `checkout` displayed the Hive with unrelated work and a message that no sessions matched. Searching a crew member beyond the short preview also failed on mobile. Search now examines the full live crew and conversations. It keeps parents for context without counting them as additional matches. In the web demo, **Checkout** and **Checkout button copy** make two results. Arrow Down and Enter target the first actual match.

On iOS and Android, fold the Hive, search `benchmark view` and clear it. **Benchmark the list view** appears under Scout during search and the Hive returns to its folded state after clearing. The normal preview stays short. The shared mobile library now provides all live rows before the preview limit. Native filters also match different words across title, project, branch and pull request number.

[Web before](images/web-hive-before.png) · [After](images/web-hive-after.png) · [Android result behind “more”](images/android-crew-after.png)

See [Sidebar.tsx:120,226](../../../apps/web/src/ui/sidebar/Sidebar.tsx), [HiveSection.tsx:151](../../../apps/web/src/ui/hive/HiveSection.tsx), [web match selection](../../../apps/web/src/ui/sidebar/hive-search.ts), [hive.rs:428](../../../crates/mobile-link/src/hive.rs), [iOS Workspace.swift:539](../../../apps/ios/Halterio/Model/Workspace.swift) and [Android Workspace.kt:301](../../../apps/android/app/src/main/java/dev/halterio/android/model/Workspace.kt).

### P2 · Empty screens offered the wrong next step

An empty project could look like a brand-new account. A disconnected phone could prompt someone to create their first session. A person looking for a misspelled name had to guess what was searchable or undo filters manually.

- Desktop distinguishes loading, no history and no active sessions in the selected project. The command palette explains, for example, when a file query needs a second character or a connected workspace. Search fields offer a clear action.
- Web can search all projects without discarding the query, or clear the search and return focus. Results include matching side chats even when the parent is present only for context.
- Both phone apps separate connecting, no computer, offline without cached sessions, no history and an empty filter. A miss offers the appropriate reset above the keyboard. Existing offline history remains searchable.

[iPhone before](images/ios-search-before.png) · [After](images/ios-search-after.png) · [Android after](images/android-search-after.png)

See [shell.rs:11385](../../../crates/ui/src/shell.rs), [command_palette.rs:1543](../../../crates/ui/src/shell/command_palette.rs), [iOS ThreadsScreen.swift:305](../../../apps/ios/Halterio/Screens/Threads/ThreadsScreen.swift) and [Android ThreadsScreen.kt:389](../../../apps/android/app/src/main/java/dev/halterio/android/screens/ThreadsScreen.kt).

## 3. Make controls readable and predictable

### P2 · Keyboard navigation broke across layers on the web

Opening a drawer could leave focus behind it. A menu in a modal could render outside the active dialog. Selection, closing and returning were inconsistent across pickers and pane tabs.

- Drawer, menu and dialog dismissal now proceeds one layer at a time. Escape returns focus to the control that opened that layer. The mobile model picker has a visible Done action.
- The model favorite, transcript Copy, pane Close and completed crew pull-request link have independent targets. The latter was found when WebKit finished loading Overview during a search. The check now waits for Overview explicitly.
- Tab accepts a suggestion while typing. Shift+Tab can enter the suggestions. Escape returns to the draft. Arrow keys move between pane tabs. Overflowing code and diffs accept keyboard focus and horizontal arrows, including in WebKit.
- Visible labels and accessible names agree. Secondary detail uses descriptions. The signed-out view has a main landmark, and dark destructive buttons have legible text.

[Keyboard focus on the pull request](images/web-focus.png) · [Shell.tsx:166](../../../apps/web/src/app/Shell.tsx) · [Dialog.tsx:60](../../../apps/web/src/ui/primitives/Dialog.tsx) · [Popover.tsx:144](../../../apps/web/src/ui/primitives/Popover.tsx) · [ModelPicker.tsx:364](../../../apps/web/src/ui/composer/ModelPicker.tsx) · [DoneBlock.tsx:26](../../../apps/web/src/ui/surfaces/overview/DoneBlock.tsx) · [Changes.tsx:793](../../../apps/web/src/ui/surfaces/changes/Changes.tsx)

### P2 · Larger text hid mobile settings and crowded navigation

At 175% Android font size the Edits control could shrink to “E”. When labels no longer fit, the model and permission settings now move above the attachment, microphone and send or stop actions. New session wraps its destination choices. The two apps preserve separate hit areas for stopping and dictating. In iOS the active stack also stays above invisible tabs that could intercept taps.

The tab bars fit the available width. iOS limits caption growth and offers its large content viewer. Android fits a consistent type size across destinations. Very long project and branch chips can still truncate after two lines, and model names after three. Open the picker for the full selection.

[Android before the composer layout pass](images/android-composer-before.png) · [After](images/android-composer-after.png) · [iPhone New session at large text](images/ios-new-after.png) · [SwiftUI controls](../../../apps/ios/Halterio/Screens/Composer/ComposerControls.swift) · [Compose controls](../../../apps/android/app/src/main/java/dev/halterio/android/screens/ComposerControls.kt)

### P2 · Headings faded into the wallpaper

Both phone apps now darken the upper part of tab backgrounds below the status bar while preserving the illustration on the new-session canvas. On the iPhone Settings demo, the muted account caption against a nearby background sample improved from **2.66∶1 to 5.59∶1**. The comparison uses the same text token and a background pixel at (60, 202) in the 402 × 874 captures. It describes one location on one wallpaper. iOS search and composer prompts also use explicit text colors.

[iPhone before the contrast pass](images/ios-wallpaper-before.png) · [After](images/ios-wallpaper-after.png) · [WallpaperHero.swift:137](../../../apps/ios/Halterio/Wallpaper/WallpaperHero.swift) · [WallpaperHero.kt:130](../../../apps/android/app/src/main/java/dev/halterio/android/wallpaper/WallpaperHero.kt)

### P3 · Entry screens should look like the same product

The wing mark was barely visible against the dark sign-in screen. Web sign-in and workspace selection now use the full-color mark on dark backgrounds and its indigo tile on light backgrounds. The dark sidebar, amber primary action, running and waiting indicators, and dense desktop rows stay familiar. This follows the [identity guide](../../design/halterio-identity.md). See [SignedOut.tsx:23](../../../apps/web/src/app/SignedOut.tsx) and [theme.ts](../../../apps/web/src/app/theme.ts).

[Sign-in before](images/web-sign-in-before.png) · [After](images/web-sign-in-after.png) · [Light workspace creation](images/web-workspace-light.png)

## 4. How we verified the changes

This was a review of working interfaces with local data. Three supervised Astra agents implemented the desktop, native mobile and web changes in one checkout. We checked the combined result against the [sidebar](../../design/sidebar-redesign.md), [mobile](../../design/mobile-app.md) and [web](../../design/web-app.md) designs. The [Web Interface Guidelines](https://raw.githubusercontent.com/vercel-labs/web-interface-guidelines/main/command.md) informed the review of keyboard access, labels, layout, feedback and recovery.

We checked both the layout and the effect of each interaction. For example, a cleared search should restore the correct list, focus and Hive disclosure. A denied or failed action should leave a way to continue. We exercised small windows, large text, light and dark themes, disconnection, missing results, and long or queued content. The web scope was the signed-in app and its entry screens. The marketing site is separate.

The 61 captures use demo workspaces, desktop fixtures or a local test account with synthetic projects. Five are Android Compose test renders. Ten “before” captures come from intermediate builds on the branch, immediately before the relevant fix. They show the iPad approval labels, the Android composer, the iPhone wallpaper, the iPhone keyboard during a retry, the web answer timer, the computer access screen on both phones, the session details on both tablets and the Android tablet retry. The other “before” captures show the original behavior at `e336d61`.

| Surface | Verification | Result |
| --- | --- | --- |
| Desktop on macOS, Apple silicon | Native build, GPUI tests and rendered examples. Minimum window, enlarged text, scroll and keyboard actions. | Build succeeded. 3,501 tests passed, 3 ignored. The offline dialog fixture also passed its own test. |
| iOS 26.5 simulators | iPhone 17 Pro and iPad Air 11-inch. Unit and UI tests, software keyboard, large Dynamic Type, split navigation and approvals. | iPhone 421 passed, 12 skipped. iPad 426 passed, 7 skipped. The two suites overlap. |
| iPhone over Direct Link | [End-to-end check](../../../apps/ios/HalterioTests/LiveRequestTests.swift) on a separate local host with the mock agent. | Passed. The phone paired, opened a session and sent two answers together. The agent echoed the three expected labels. The test settled the session and forgot the host. Session and composer tests also passed. [Project checks](../../../apps/ios/HalterioTests/LiveProjectTests.swift) passed both with and without workspace access. The positive case cloned a read-only loopback repository through the app’s address parser. |
| Android | Debug build, JVM and Compose tests, plus Pixel emulator taps and large-text captures. | Build succeeded. 410 tests passed, including a split-pane approval at 800 dp, 200% font scale, and keyboard insets of 280 dp on the phone and 400 dp on the tablet. |
| Signed-in phones | Local account relay and two test computers running the mock agent. Both phones opened the same question. | Both showed the same four allowed and three denied permissions on the second computer. The Android project picker explained the denial. One reply on Android updated both transcripts. |
| iPhone account and Cloud | Separate tests of [account access](../../../apps/ios/HalterioTests/LiveAccountTests.swift), [Cloud through a paired host](../../../apps/ios/HalterioTests/LiveCloudTests.swift) and [the first pairing of a Cloud computer](../../../apps/ios/HalterioTests/LiveAccountCloudTests.swift). | All three passed. A local Cloud test service and local engines exercised scope reporting, session replies, Stop, Start and sign-out. The mock agent's refusal to start a new Cloud session was also checked. |
| Shared mobile library and remote access | Live-row selection, preview limits, ownership, reported grants and permission changes. | 186 mobile library and 175 remote library tests passed. The remote suite ignored one LAN discovery test. |
| Web app and server | Bun 1.5.0, both TypeScript checks, production build and tests without the optional rig. | 1,312 client and 288 server tests passed. The 31 rig cases are discussed below. |
| Browser demo | Playwright 1.56.1 and axe 4.14.1 on Chromium 141, Firefox 142 and WebKit 26. Wide and narrow views, both themes, all eight right-pane tools. | 112 states per engine passed the selected axe rules and the interaction checks. |
| Signed-in web app | Local development sign-in through the production build, two mock computers, search recovery, resize, Escape and reload. | All three browsers passed with a fresh workspace and an existing history. Each browser also sent the expected three labels at 390 × 395 to each computer, reloaded the second session and reopened the first. The server’s content security policy stayed in force. Each also retained its device identity across reloads in the [browser check](../../../apps/web/scripts/device-key-check.ts). |

In the initial Chromium pass, **34 of 41 states** triggered an axe rule. Accessible names differed from visible text in 29 states. Targets were too small or close together in 22, text contrast failed in four and content lacked a landmark in two. These groups overlap. The expanded run includes the original 41 states. Firefox used narrow touch viewports without mobile viewport emulation. Zero reported violations describes these checks only. It does not establish accessibility conformance.

### Repeat the key checks

Run these desktop examples from the repository root on a machine that can open a GPUI window. The [sidebar fixture](../../../crates/ui/examples/sidebar-fixture.rs) also documents the project and shelf variants.

```sh
HALTERIO_FIXTURE_SIZE=640x480 HALTERIO_SIDEBAR_WORKING=open \
  HALTERIO_SIDEBAR_SNOOZE=1 HALTERIO_SIDEBAR_SETTLED=full \
  cargo run --locked -p halterio-ui --features project-palette-fixture \
  --example sidebar-fixture -- --capture target/ux-check

HALTERIO_FIXTURE_SIZE=640x480 HALTERIO_QUESTION_REVIEW=1 \
  cargo run --locked -p halterio-ui --features question-panel-fixture \
  --example question-panel-fixture -- --capture target/ux-check
```

- **Mobile.** Follow the [iOS UI tests](../../../apps/ios/README.md#ui-tests) and [Android tests](../../../apps/android/README.md#tests). In the demo, fold the Hive, search `benchmark view`, clear, then try `orchid`. Recover with the keyboard up. With larger text, inspect each approval choice and the composer’s model, permissions and send controls.
- **Computer access.** Open the computer detail page with `-screen accountComputer` on iOS or `halterio://demo?screen=accountComputer` on Android. Scroll to Access for this phone. Check that the name stays visible and the labels describe defaults. Compare a connection to a [local account](../../../apps/ios/README.md#halterio-account) or [Android test host](../../../apps/android/README.md#halterio-account). A current host reports its actual permissions.
- **Mobile decisions.** In a debug build, use `-screen thread -demoSpeed 0 -requestFixture plan` on iOS or `halterio://demo?screen=thread&speed=0&requestFixture=plan` on Android. Select the rollout, pick two checks, go back, then submit. Switch `plan` to `failed` and verify the answers survive. Try `binary`, `long`, `editor` and `offline` for other cases. The [iOS UI tests](../../../apps/ios/HalterioUITests/RequestTests.swift) and [Android navigation tests](../../../apps/android/app/src/test/java/dev/halterio/android/NavigationTests.kt) cover the interaction paths.
- **Web.** The [web check instructions](../../../apps/web/README.md#local-interaction-and-accessibility-checks) cover a short interaction run, the full `--matrix` and the signed-in `--rig` exercise and its optional `--questions` flag. The [test script](../../../scripts/web/ux-smoke.mjs) records the viewports, states and expectations. Resize through 390 × 366 with queued work and through 320 × 300 in workspace selection. Verify the buttons are visible and clickable.

### Limits and follow-up

- Native desktop rendering was checked on macOS. Windows and Linux remain unverified. Mobile work used simulators and emulators. The Android tablet returned black screenshots even though its accessibility tree responded. We inspected native Compose test renders of its split view and retry dialog. A visual check on the running Android tablet is still outstanding. The Android emulator’s test input method accepted and submitted a typed override but kept the system keyboard hidden during that particular check. The iPhone check used its software keyboard. Hardware keyboards, physical touch devices and a full VoiceOver, TalkBack or desktop screen-reader pass remain useful follow-ups.
- The desktop suite leaves out two timing benchmarks and a live simulator test. The seven iOS checks requiring a host or account passed separately with local fixtures. They use separate [pairing and session storage](../../../apps/ios/HalterioTests/SavedSessionsTests.swift) for each run, so two test accounts with the same workspace ID cannot reuse the simulator’s cached list. Five additional checks require an iPad and passed there. Cloud tests used a local substitute for the service and a mock agent. No production account or live provider session was used to test a task.
- The five existing backend integration files have **one passing case and 30 blocked or failing cases** against the opt-in rig. Bun 1.2.20 reported all 30 separately. The project’s Bun 1.5.0 reported 23 failures because it counted the failed setup for eight terminal tests once. Those clients supply a static token without the normal browser connection setup. Current hosts refused the older connection. Using the existing encrypted test client in a temporary diagnostic run gave 12 passes and 19 failures, including operations that assume terminal or administrator access. The [browser’s default permissions](../../design/one-connection-model.md#4-scopes-for-account-devices) exclude both. The five test files, browser connection logic and host permission policies are unchanged. In a separate UI check, the terminal refusal explained where to change access and left Try again visible at 320 px. Updating those tests to exercise the supported connection and permission combinations is separate work.
- Rust formatting checks found no differences on the lines changed here. The workspace still has formatting differences on unrelated lines.
- The original desktop dialog example unexpectedly queried Grok and Cursor usage while rendering sample data. The run was stopped when this appeared in the logs. There was no indication that a prompt or message was sent. The [fixture](../../../crates/ui/examples/agent-dialog-fixture.rs) now serves only its sample attachments in memory. Approval, choice, unanswered and change-review scenes rendered with outbound networking denied.
