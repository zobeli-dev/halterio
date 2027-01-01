import XCTest

/// Real taps for what unit tests can't reach: menus and swipes. Screenshots
/// are attached to the result bundle (`xcrun xcresulttool export attachments`).
final class MenuTests: XCTestCase {
    private func launch(_ arguments: [String]) -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = arguments + ["-demoSpeed", "0"]
        app.launch()
        return app
    }

    private func attach(_ app: XCUIApplication, _ name: String) {
        let shot = XCTAttachment(screenshot: app.screenshot())
        shot.name = name
        shot.lifetime = .keepAlways
        add(shot)
    }

    @MainActor
    func testComputerNameStaysWithThePhonesAccessDetails() {
        let app = launch(["-screen", "accountComputer", "-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityL"])
        func header(_ title: String) -> XCUIElement {
            app.descendants(matching: .any)
                .matching(NSPredicate(format: "identifier == 'screenTitle' AND label == %@", title)).firstMatch
        }
        XCTAssertTrue(header("Computer details").waitForExistence(timeout: 10))
        // On iPad the detail column occupies the right side.
        let start = app.coordinate(withNormalizedOffset: CGVector(dx: 0.75, dy: 0.8))
        let end = app.coordinate(withNormalizedOffset: CGVector(dx: 0.75, dy: 0.2))
        start.press(forDuration: 0.1, thenDragTo: end)
        XCTAssertTrue(header("Mac mini").waitForExistence(timeout: 5))
        let admin = app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH 'Admin, Off by default'")).firstMatch
        for _ in 0..<4 where !admin.isHittable { start.press(forDuration: 0.1, thenDragTo: end) }
        XCTAssertTrue(admin.isHittable)
        XCTAssertTrue(header("Mac mini").exists)
        attach(app, "account-access")
    }

    /// The project is picked on its own screen, which closes on the pick;
    /// another computer then starts from its own first project.
    func testPickingAProjectOnItsScreen() {
        let app = launch(["-screen", "newThread"])
        let project = app.buttons["Project"]
        XCTAssertTrue(project.waitForExistence(timeout: 10))
        attach(app, "before")
        project.tap()
        let other = app.buttons["docs-site"]
        XCTAssertTrue(other.waitForExistence(timeout: 5))
        // Where each one is, under its name.
        XCTAssertEqual(other.value as? String, "~/code/docs-site")
        attach(app, "project-screen")
        other.tap()
        XCTAssertTrue(app.buttons["Computer menu"].waitForExistence(timeout: 5))
        sleep(1)
        XCTAssertEqual(app.buttons["Project"].value as? String, "docs-site")
        attach(app, "after-project")
        app.buttons["Computer menu"].tap()
        app.buttons["Air"].tap()
        sleep(1)
        attach(app, "after-computer")
        // Air's own project, not Studio's leftover.
        XCTAssertEqual(app.buttons["Project"].value as? String, "design-tokens")
    }

    /// On a Cloud computer the project screen lists the account's GitHub
    /// repositories no project covers, and picking one names it.
    func testACloudComputerOffersTheAccountsGithubRepositories() {
        let app = launch(["-screen", "newThread", "-demoAccount", "YES"])
        let computer = app.buttons["Computer menu"]
        XCTAssertTrue(computer.waitForExistence(timeout: 10))
        computer.tap()
        app.buttons["Cloud computer"].tap()
        sleep(1)
        app.buttons["Project"].tap()
        let repo = app.buttons["acme/infra"]
        XCTAssertTrue(repo.waitForExistence(timeout: 5))
        // `billing` is a project there already: not listed again.
        XCTAssertFalse(app.buttons["acme/billing"].exists)
        attach(app, "github-section")
        repo.tap()
        XCTAssertTrue(computer.waitForExistence(timeout: 5))
        sleep(1)
        attach(app, "picked")
        XCTAssertEqual(app.buttons["Project"].value as? String, "acme/infra")
        XCTAssertTrue(app.staticTexts["Clones acme/infra here, then runs in a new worktree."].exists)
    }

    /// Adding a project from the phone: into the computer's folders, down
    /// to a repository, and it is the session's project.
    func testAddingAFolderAsAProject() {
        let app = launch(["-screen", "newThread"])
        let project = app.buttons["Project"]
        XCTAssertTrue(project.waitForExistence(timeout: 10))
        project.tap()
        let add = app.buttons["Add a project"]
        XCTAssertTrue(add.waitForExistence(timeout: 5))
        add.tap()
        let folder = app.buttons["Folder"]
        XCTAssertTrue(folder.waitForExistence(timeout: 5))
        attach(app, "add-project")
        folder.tap()
        let code = app.buttons["code"]
        XCTAssertTrue(code.waitForExistence(timeout: 5))
        attach(app, "home")
        code.tap()
        let playground = app.buttons["playground"]
        XCTAssertTrue(playground.waitForExistence(timeout: 5))
        XCTAssertEqual(playground.value as? String, "Git repository")
        playground.tap()
        let confirm = app.buttons["Add “playground”"]
        XCTAssertTrue(confirm.waitForExistence(timeout: 5))
        attach(app, "folder")
        confirm.tap()
        XCTAssertTrue(app.buttons["Computer menu"].waitForExistence(timeout: 5))
        sleep(1)
        attach(app, "added")
        XCTAssertEqual(app.buttons["Project"].value as? String, "playground")
    }

    /// A clone from a typed address, and a folder that is a project
    /// already is used, not added twice.
    func testCloningAnAddressAndReusingAProjectsFolder() {
        let app = launch(["-screen", "newThread"])
        let project = app.buttons["Project"]
        XCTAssertTrue(project.waitForExistence(timeout: 10))
        project.tap()
        app.buttons["Add project"].tap()
        let git = app.buttons["Git address"]
        XCTAssertTrue(git.waitForExistence(timeout: 5))
        git.tap()
        let field = app.textFields["Repository address"]
        XCTAssertTrue(field.waitForExistence(timeout: 5))
        let clone = app.buttons["Clone"]
        XCTAssertFalse(clone.isEnabled)
        field.tap()
        field.typeText("acme/mobile-shell")
        XCTAssertTrue(clone.isEnabled)
        attach(app, "clone")
        clone.tap()
        XCTAssertTrue(app.buttons["Computer menu"].waitForExistence(timeout: 5))
        sleep(1)
        XCTAssertEqual(app.buttons["Project"].value as? String, "mobile-shell")

        app.buttons["Project"].tap()
        app.buttons["Add project"].tap()
        app.buttons["Folder"].tap()
        app.buttons["code"].tap()
        app.buttons["halterio"].tap()
        let use = app.buttons["Use “halterio”"]
        XCTAssertTrue(use.waitForExistence(timeout: 5))
        use.tap()
        XCTAssertTrue(app.buttons["Computer menu"].waitForExistence(timeout: 5))
        sleep(1)
        XCTAssertEqual(app.buttons["Project"].value as? String, "halterio")
    }

    /// The composer sits on the keyboard, and a tap outside it puts the
    /// keyboard away.
    func testComposerRidesTheKeyboardAndATapOutsideDismissesIt() {
        let app = launch(["-screen", "newThread"])
        let field = app.textFields["Describe a task for your agent…"]
        XCTAssertTrue(field.waitForExistence(timeout: 10))
        field.tap()
        let keyboard = app.keyboards.firstMatch
        XCTAssertTrue(keyboard.waitForExistence(timeout: 5))
        sleep(1)
        attach(app, "focused")
        // The whole composer, send button included, clears the keyboard.
        let send = app.buttons["Send"]
        XCTAssertTrue(send.exists)
        XCTAssertLessThanOrEqual(send.frame.maxY, keyboard.frame.minY)
        XCTAssertGreaterThan(send.frame.maxY, keyboard.frame.minY - 80)

        app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.3)).tap()
        let gone = expectation(for: NSPredicate(format: "exists == false"), evaluatedWith: keyboard)
        wait(for: [gone], timeout: 5)
        sleep(1)
        attach(app, "dismissed")
    }

    @MainActor
    func testSessionSearchFromHeader() {
        let app = launch(["-demo", "YES"])
        let search = app.buttons["Search"]
        XCTAssertTrue(search.waitForExistence(timeout: 10))
        XCTAssertTrue(search.isHittable)
        search.tap()
        let field = app.textFields["session-search"]
        XCTAssertTrue(field.waitForExistence(timeout: 5))
        let close = app.buttons["Close search"]
        XCTAssertTrue(close.isHittable)
        close.tap()
        XCTAssertTrue(field.waitForNonExistence(timeout: 5))
        XCTAssertTrue(search.isHittable)
    }

    @MainActor
    func testSearchRevealsACrewMemberWithoutExpandingTheHivePermanently() {
        let app = launch(["-screen", "threads"])
        let disclosure = app.buttons["hive-disclosure"]
        XCTAssertTrue(disclosure.waitForExistence(timeout: 10))
        disclosure.tap()
        XCTAssertEqual(disclosure.value as? String, "Collapsed")
        app.buttons["Search"].tap()
        let field = app.textFields["session-search"]
        XCTAssertTrue(field.waitForExistence(timeout: 5))
        field.typeText("benchmark view")
        let member = app.buttons.matching(NSPredicate(format: "label CONTAINS 'Benchmark the list view'")).firstMatch
        XCTAssertTrue(member.waitForExistence(timeout: 5))
        XCTAssertTrue(member.isHittable)
        XCTAssertFalse(disclosure.exists)
        app.buttons["Close search"].tap()
        XCTAssertTrue(disclosure.waitForExistence(timeout: 5))
        XCTAssertEqual(disclosure.value as? String, "Collapsed")
        XCTAssertFalse(member.exists)
    }

    @MainActor
    func testLargeTextNewSessionDestinations() {
        let app = launch(["-screen", "newThread", "-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityL"])
        let destination = app.buttons["Run on"]
        XCTAssertTrue(destination.waitForExistence(timeout: 10))
        let model = app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Model:'")).firstMatch
        let controls = [app.buttons["Project"], app.buttons["Computer menu"], model, app.buttons["Dictate"], destination]
        for (index, control) in controls.enumerated() {
            XCTAssertTrue(control.isHittable)
            // XCUI subtracts fractional coordinates and can report 43.99999999999994 for 44 pt.
            XCTAssertGreaterThanOrEqual(control.frame.height, 44 - 0.001)
            for other in controls.dropFirst(index + 1) {
                XCTAssertFalse(control.frame.intersects(other.frame))
            }
        }
        XCTAssertEqual(destination.value as? String, "New worktree")
        attach(app, "large-new-session")
        destination.tap()
        app.buttons["Current checkout"].tap()
        XCTAssertEqual(destination.value as? String, "Current checkout")
        let send = app.buttons["Send"]
        XCTAssertFalse(send.isEnabled)
        let field = app.textFields["Describe a task for your agent…"]
        field.tap()
        field.typeText("Review the current changes")
        XCTAssertTrue(send.isEnabled)
        XCTAssertFalse(destination.exists)
    }

    @MainActor
    func testLargeTextPermissionChoices() {
        let app = launch(["-screen", "thread", "-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityL"])
        let card = app.descendants(matching: .any)["pending-request"]
        let choices = ["Deny", "Allow for session", "Allow"].map { card.buttons[$0] }
        XCTAssertTrue(choices[1].waitForExistence(timeout: 10))
        for choice in choices {
            XCTAssertTrue(choice.isHittable)
            XCTAssertGreaterThanOrEqual(choice.frame.width, 44 - 0.001)
            XCTAssertGreaterThanOrEqual(choice.frame.height, 44 - 0.001)
        }
        // A short request should hug the last choice, even on a tall screen.
        XCTAssertLessThanOrEqual(card.frame.maxY - choices[2].frame.maxY, 20)
        let model = app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Model:'")).firstMatch
        let access = app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Access:'")).firstMatch
        XCTAssertTrue(model.isHittable && access.isHittable)
        XCTAssertFalse(model.frame.intersects(access.frame))
        XCTAssertFalse(access.frame.intersects(app.buttons["Dictate"].frame))
        // A phone has no room for all three full-size labels on one line.
        if app.frame.width <= 402 {
            for (first, next) in zip(choices, choices.dropFirst()) {
                XCTAssertLessThanOrEqual(first.frame.maxY, next.frame.minY)
            }
        }
        attach(app, "large-permission-choices")
        let field = app.textFields["Reply to Claude Code…"]
        field.tap()
        let keyboard = app.keyboards.firstMatch
        XCTAssertTrue(keyboard.waitForExistence(timeout: 5))
        XCTAssertLessThanOrEqual(field.frame.maxY, keyboard.frame.minY)
        attach(app, "large-permission-keyboard")
        choices[1].tap()
        XCTAssertTrue(card.waitForNonExistence(timeout: 5))
    }

    @MainActor
    func testLargeTextTabBar() {
        let app = launch(["-demo", "YES", "-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityL"])
        let sessions = app.buttons["Sessions"]
        XCTAssertTrue(sessions.waitForExistence(timeout: 10))
        XCTAssertTrue((sessions.value as? String)?.contains("need you") == true)
        let tabs = [sessions, app.buttons["Computers"], app.buttons["Settings"], app.buttons["New session"].firstMatch]
        for (left, right) in zip(tabs, tabs.dropFirst()) {
            XCTAssertGreaterThanOrEqual(left.frame.height, 44)
            XCTAssertLessThanOrEqual(left.frame.maxX, right.frame.minX)
        }
        attach(app, "large-text-tabs")
        app.buttons["Computers"].tap()
        XCTAssertTrue(app.buttons["Computers"].isSelected)
    }

    @MainActor
    func testProjectSearchCanBeCleared() {
        let app = launch(["-screen", "projectPicker"])
        let field = app.textFields["Search projects"]
        XCTAssertTrue(field.waitForExistence(timeout: 10))
        field.tap()
        field.typeText("orchid")
        let clear = app.buttons["Clear"]
        XCTAssertTrue(clear.waitForExistence(timeout: 5))
        XCTAssertGreaterThanOrEqual(clear.frame.width, 44)
        XCTAssertGreaterThanOrEqual(clear.frame.height, 44)
        clear.tap()
        XCTAssertTrue(app.buttons["docs-site"].waitForExistence(timeout: 5))
        field.typeText("halterio")
        XCTAssertFalse(app.buttons["docs-site"].exists)
    }

    /// Search shows the Snoozed matches without a misleading collapse
    /// control. Clearing lets you type again, resetting returns to Sessions.
    @MainActor
    func testSessionSearchRecovery() {
        let app = launch(["-screen", "snoozed"])
        let field = app.textFields["session-search"]
        XCTAssertTrue(field.waitForExistence(timeout: 10))
        let review = app.buttons.containing(.staticText, identifier: "Review PR #214").firstMatch
        XCTAssertTrue(review.waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["Snoozed sessions, 1"].exists)
        app.buttons["Clear search"].tap()
        field.typeText("orchid")
        let reset = app.buttons["Show all sessions"]
        XCTAssertTrue(reset.waitForExistence(timeout: 5))
        XCTAssertTrue(reset.isHittable)
        attach(app, "session-search-no-matches")
        reset.tap()
        XCTAssertTrue(app.buttons["Search"].waitForExistence(timeout: 5))
        XCTAssertFalse(field.exists)
    }

    /// Swipe a session left to settle it; it moves under Settled.
    @MainActor
    func testSwipeSettlesASession() {
        let app = launch(["-demo", "YES"])
        XCTAssertTrue(app.buttons["Sessions"].waitForExistence(timeout: 10))
        // A title partially under the floating tab bar can still report as hittable.
        // Fold the Hive and drag across the cell, away from the bar and the screen edge.
        app.buttons["hive-disclosure"].tap()
        // The list itself: on an iPad it's the sidebar, not the screen's middle.
        let list = app.collectionViews.firstMatch
        let row = list.cells.containing(.staticText, identifier: "Add dark mode toggle").firstMatch
        for _ in 0 ..< 6 {
            if row.isHittable, row.frame.midY < app.buttons["Sessions"].frame.minY { break }
            list.swipeUp(velocity: .slow)
        }
        XCTAssertTrue(row.waitForExistence(timeout: 5))
        let start = row.coordinate(withNormalizedOffset: CGVector(dx: 0.8, dy: 0.5))
        let end = row.coordinate(withNormalizedOffset: CGVector(dx: 0.4, dy: 0.5))
        start.press(forDuration: 0.05, thenDragTo: end, withVelocity: .slow, thenHoldForDuration: 0.1)
        let settle = app.buttons["Settle"].firstMatch
        XCTAssertTrue(settle.waitForExistence(timeout: 5))
        attach(app, "swiped")
        settle.tap()
        sleep(1)
        attach(app, "after-settle")
        // The Settled header sits below the fold; List builds rows lazily.
        let settled = app.buttons["Settled sessions, 1"]
        for _ in 0 ..< 4 where !settled.exists { list.swipeUp() }
        XCTAssertTrue(settled.waitForExistence(timeout: 5))
        attach(app, "settled")
    }

    /// The tab bar is Sessions, Computers and Settings; Settings is a tab
    /// root with the account at the top, and Appearance pushes over it.
    func testSettingsIsTheThirdTab() {
        let app = launch(["-demo", "YES"])
        let settings = app.buttons["Settings"]
        XCTAssertTrue(settings.waitForExistence(timeout: 10))
        XCTAssertFalse(app.buttons["Review"].exists)
        let order = ["Sessions", "Computers", "Settings"].map { app.buttons[$0].frame.midX }
        XCTAssertEqual(order, order.sorted())
        settings.tap()
        XCTAssertTrue(app.buttons["Sign in to Halterio"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.staticTexts["Version"].exists)
        attach(app, "settings")
        app.buttons["Appearance"].tap()
        XCTAssertTrue(app.staticTexts["Glass"].waitForExistence(timeout: 5))
        // A phone pushes it over the tab bar; an iPad's split shows it
        // beside the list, whose tab bar stays.
        let split = UIDevice.current.userInterfaceIdiom == .pad && app.windows.firstMatch.frame.width >= 700
        XCTAssertEqual(app.buttons["Settings"].isHittable, split)
        attach(app, "appearance")
    }

    /// The composer's model picker with real taps: another agent's model,
    /// an effort, fast mode; then the "/" list puts a command in the draft.
    func testThePickerAndTheSlashList() {
        let app = launch(["-screen", "attachmentMessage"])
        let chip = app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Model:'")).firstMatch
        XCTAssertTrue(chip.waitForExistence(timeout: 10))
        chip.tap()
        let codex = app.buttons["Codex"]
        XCTAssertTrue(codex.waitForExistence(timeout: 5))
        attach(app, "picker")
        codex.tap()
        app.buttons["GPT-5.5"].tap()
        // The sheet stays open for the effort.
        XCTAssertTrue(app.buttons["Low"].waitForExistence(timeout: 5))
        app.buttons["Low"].tap()
        app.buttons["Fast"].tap()
        attach(app, "picked")
        app.buttons["Done"].tap()
        let picked = app.buttons["Model: Codex GPT-5.5, Low effort, fast"]
        XCTAssertTrue(picked.waitForExistence(timeout: 5))

        let field = app.textFields["Reply to Codex…"]
        XCTAssertTrue(field.waitForExistence(timeout: 5))
        field.tap()
        field.typeText("/comp")
        let compact = app.buttons.matching(NSPredicate(format: "label BEGINSWITH '/compact'")).firstMatch
        XCTAssertTrue(compact.waitForExistence(timeout: 5))
        attach(app, "slash")
        compact.tap()
        // The field is found by its placeholder only while empty.
        XCTAssertTrue(app.textFields.matching(NSPredicate(format: "value == '/compact '")).firstMatch.waitForExistence(timeout: 5))
    }
}
