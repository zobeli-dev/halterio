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

    /// Swipe a session left to settle it; it moves under Settled.
    func testSwipeSettlesASession() {
        let app = launch(["-demo", "YES"])
        XCTAssertTrue(app.buttons["Sessions"].waitForExistence(timeout: 10))
        // The demo's Hive section sits above it, so the row starts below the fold.
        let row = app.staticTexts["Add dark mode toggle"].firstMatch
        // The list itself: on an iPad it's the sidebar, not the screen's middle.
        let list = app.collectionViews.firstMatch
        for _ in 0 ..< 6 where !row.isHittable { list.swipeUp(velocity: .slow) }
        XCTAssertTrue(row.waitForExistence(timeout: 5))
        row.swipeLeft()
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
