import XCTest

/// The iPad's split layout (docs/design/mobile-app.md §3) and a hardware
/// keyboard's shortcuts, on demo data. Skipped on a phone, and in an iPad
/// window too narrow for two columns (it shows the phone's layout).
final class SplitLayoutTests: XCTestCase {
    @MainActor
    private func launch(_ arguments: [String]) throws -> XCUIApplication {
        guard UIDevice.current.userInterfaceIdiom == .pad else { throw XCTSkip("The split layout is the iPad's") }
        let app = XCUIApplication()
        app.launchArguments = arguments + ["-demoSpeed", "0", "-effect", "none"]
        app.launch()
        let window = app.windows.firstMatch
        XCTAssertTrue(window.waitForExistence(timeout: 10))
        guard window.frame.width >= 700 else { throw XCTSkip("The window is too narrow for two columns") }
        return app
    }

    @MainActor
    private func attach(_ app: XCUIApplication, _ name: String) {
        let shot = XCTAttachment(screenshot: app.screenshot())
        shot.name = name
        shot.lifetime = .keepAlways
        add(shot)
    }

    /// A screen's header whose title is `title` (title and subtitle read as one).
    @MainActor
    private func header(_ app: XCUIApplication, _ title: String) -> XCUIElement {
        app.descendants(matching: .any).matching(NSPredicate(format: "identifier == 'screenTitle' AND label BEGINSWITH %@", title)).firstMatch
    }

    @MainActor
    func testTheListStaysBesideTheOpenSessionAndPickingAnotherReplacesIt() throws {
        let app = try launch(["-screen", "thread"])
        XCTAssertTrue(header(app, "Fix auth token refresh").waitForExistence(timeout: 10))
        // The list is beside it, and its root has no Back.
        XCTAssertTrue(app.staticTexts["Sessions"].firstMatch.isHittable)
        XCTAssertFalse(app.buttons["Back"].exists)
        attach(app, "split")

        app.staticTexts["Sync color tokens to iOS"].firstMatch.tap()
        XCTAssertTrue(header(app, "Sync color tokens to iOS").waitForExistence(timeout: 5))
        XCTAssertFalse(header(app, "Fix auth token refresh").exists)
        XCTAssertFalse(app.buttons["Back"].exists)
    }

    @MainActor
    func testLargeTextKeepsApprovalContextInTheSidebar() throws {
        let app = try launch(["-screen", "threads", "-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityL"])
        let title = "Fix auth token refresh"
        let row = app.buttons.matching(NSPredicate(format: "label CONTAINS %@", title)).firstMatch
        XCTAssertTrue(row.waitForExistence(timeout: 10))
        for name in ["web-app", "Studio", "Needs you"] {
            XCTAssertTrue(row.label.contains(name))
        }
        attach(app, "large sidebar approval")
        // A truncated label can still have the full accessibility name.
        // The narrow column must give the computer more than a separator.
        let computer = row.staticTexts["Studio"].firstMatch
        XCTAssertTrue(computer.exists)
        XCTAssertGreaterThan(computer.frame.width, computer.frame.height)
        row.tap()
        XCTAssertTrue(header(app, title).waitForExistence(timeout: 5))
    }

    @MainActor
    func testTheSidebarHidesAndComesBack() throws {
        let app = try launch(["-screen", "thread"])
        let hide = app.buttons["Hide sidebar"]
        XCTAssertTrue(hide.waitForExistence(timeout: 10))
        hide.tap()
        let show = app.buttons["Show sidebar"]
        XCTAssertTrue(show.waitForExistence(timeout: 5))
        XCTAssertFalse(app.staticTexts["Sessions"].firstMatch.exists)
        attach(app, "sidebar hidden")
        show.tap()
        XCTAssertTrue(app.staticTexts["Sessions"].waitForExistence(timeout: 5))
    }

    @MainActor
    func testNothingOpenSaysSoAndOffersANewSession() throws {
        let app = try launch(["-screen", "threads"])
        XCTAssertTrue(app.staticTexts["No session open"].waitForExistence(timeout: 10))
        app.buttons["New session"].firstMatch.tap()
        XCTAssertTrue(app.textFields["Describe a task for your agent…"].waitForExistence(timeout: 5))
    }

    /// ⌘N opens New session and leaves an open one be; ⌘2 switches tabs;
    /// ⌃⌘S hides the sidebar.
    @MainActor
    func testTheKeyboardShortcuts() throws {
        let app = try launch(["-screen", "thread"])
        XCTAssertTrue(header(app, "Fix auth token refresh").waitForExistence(timeout: 10))
        app.typeKey("s", modifierFlags: [.command, .control])
        XCTAssertTrue(app.buttons["Show sidebar"].waitForExistence(timeout: 5))
        app.typeKey("s", modifierFlags: [.command, .control])
        XCTAssertTrue(app.buttons["Hide sidebar"].waitForExistence(timeout: 5))

        app.typeKey("2", modifierFlags: .command)
        XCTAssertTrue(app.staticTexts["No computer open"].waitForExistence(timeout: 5))

        app.typeKey("n", modifierFlags: .command)
        let canvas = app.textFields["Describe a task for your agent…"]
        XCTAssertTrue(canvas.waitForExistence(timeout: 5))
        canvas.tap()
        canvas.typeText("Half a task")
        // A field is found by its placeholder only while empty.
        let typed = app.textFields.matching(NSPredicate(format: "value == 'Half a task'")).firstMatch
        XCTAssertTrue(typed.waitForExistence(timeout: 5))
        app.typeKey("n", modifierFlags: .command)
        sleep(1)
        XCTAssertTrue(typed.exists)
    }
}
