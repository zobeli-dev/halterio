import XCTest

/// Exercise the actual pending request and the demo computer's echoed reply.
final class RequestTests: XCTestCase {
    @MainActor
    private func launch(_ fixture: String? = nil, screen: String = "thread") -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = ["-screen", screen, "-demoSpeed", "0"]
        if let fixture { app.launchArguments += ["-requestFixture", fixture] }
        app.launch()
        return app
    }

    @MainActor
    private func choosePlan(_ fixture: String) -> XCUIApplication {
        let app = launch(fixture)
        let review = app.buttons["Review and answer"]
        XCTAssertTrue(review.waitForExistence(timeout: 10))
        let start = app.buttons["Start the rollout"]
        XCTAssertFalse(start.exists)
        review.tap()
        XCTAssertTrue(start.waitForExistence(timeout: 5))
        // XCTest can enumerate the underlying session even while the native
        // sheet is up. Its controls should not be reachable through the sheet.
        XCTAssertFalse(review.isHittable)
        let preview = app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS 'Release a small batch'")).firstMatch
        XCTAssertTrue(preview.exists)
        let next = app.buttons["Next"]
        XCTAssertFalse(next.isEnabled)
        start.tap()
        XCTAssertTrue(start.isSelected)
        next.tap()
        let unit = app.buttons["Unit tests"]
        let ui = app.buttons["UI tests"]
        XCTAssertTrue(unit.waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["Submit"].isEnabled)
        unit.tap()
        ui.tap()
        XCTAssertTrue(unit.isSelected && ui.isSelected)
        return app
    }

    @MainActor
    func testReviewAndSubmitEveryQuestion() {
        let app = choosePlan("plan")
        app.buttons["request-back"].tap()
        XCTAssertTrue(app.buttons["Start the rollout"].isSelected)
        app.buttons["Next"].tap()
        XCTAssertTrue(app.buttons["Unit tests"].isSelected && app.buttons["UI tests"].isSelected)
        app.buttons["Submit"].tap()
        XCTAssertTrue(app.buttons["Submit"].waitForNonExistence(timeout: 5))
        let answer = app.staticTexts.matching(NSPredicate(format: "label CONTAINS 'Start the rollout, Unit tests, UI tests'")).firstMatch
        XCTAssertTrue(answer.waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["Review and answer"].exists)
    }

    @MainActor
    func testFailedSubmissionPreservesTextAndChoices() {
        let app = choosePlan("failed")
        let answer = app.textFields["request-answer"]
        answer.tap()
        answer.typeText("Check the migration too")
        let submit = app.buttons["Submit"]
        XCTAssertTrue(submit.isHittable)
        submit.tap()
        let failure = app.descendants(matching: .any)["request-error"].firstMatch
        XCTAssertTrue(failure.waitForExistence(timeout: 5))
        XCTAssertTrue(submit.isEnabled)
        XCTAssertEqual(answer.value as? String, "Check the migration too")
        answer.tap()
        let explanation = app.staticTexts["request-override"]
        XCTAssertTrue(explanation.wait(for: \.isHittable, toEqual: true, timeout: 3))
        XCTAssertLessThanOrEqual(app.buttons["Clear answer"].frame.maxY, failure.frame.minY)
        XCTAssertTrue(submit.isHittable)
        app.buttons["Clear answer"].tap()
        XCTAssertFalse(explanation.exists)
        XCTAssertTrue(app.buttons["Unit tests"].isSelected && app.buttons["UI tests"].isSelected)
    }

    @MainActor
    func testWriteAnAnswerRespondsWithoutSendingTheChatDraft() {
        let app = launch(screen: "sideChat")
        let write = app.buttons["Write an answer"]
        XCTAssertTrue(write.waitForExistence(timeout: 10))
        let chat = app.textFields["Reply to Claude Code…"]
        chat.tap()
        chat.typeText("A separate follow-up")
        write.tap()
        let answer = app.textFields["request-answer"]
        XCTAssertTrue(answer.waitForExistence(timeout: 5))
        answer.tap()
        let submit = app.buttons["Submit"]
        XCTAssertFalse(submit.isEnabled)
        answer.typeText(" Phones first ")
        submit.tap()
        XCTAssertTrue(submit.waitForNonExistence(timeout: 5))
        let response = app.staticTexts.matching(NSPredicate(format: "label CONTAINS 'Going with “Phones first”'")).firstMatch
        XCTAssertTrue(response.waitForExistence(timeout: 5))
        XCTAssertTrue(app.textFields.matching(NSPredicate(format: "value == 'A separate follow-up'")).firstMatch.exists)
    }

    @MainActor
    func testBinaryApprovalCannotGrantSessionAccess() {
        let app = launch("binary")
        let card = app.descendants(matching: .any)["pending-request"]
        XCTAssertTrue(card.waitForExistence(timeout: 10))
        XCTAssertTrue(card.buttons["Deny"].isEnabled && card.buttons["Allow"].isEnabled)
        XCTAssertFalse(card.buttons["Allow for session"].exists)
        card.buttons["Deny"].tap()
        XCTAssertTrue(card.waitForNonExistence(timeout: 5))
    }

    @MainActor
    func testOfflineApprovalIsReadOnly() {
        let app = launch("offline")
        let card = app.descendants(matching: .any)["pending-request"]
        XCTAssertTrue(card.waitForExistence(timeout: 10))
        for title in ["Deny", "Allow"] {
            XCTAssertTrue(card.buttons[title].exists)
            XCTAssertFalse(card.buttons[title].isEnabled)
        }
    }

    @MainActor
    func testClippedPermissionOpensTheFullRequestBeforeAllowing() {
        let app = launch("long", screen: "threads")
        let sessions = app.collectionViews.firstMatch
        XCTAssertTrue(sessions.waitForExistence(timeout: 10))
        let review = sessions.buttons["Open to review"].firstMatch
        for _ in 0..<5 where !review.isHittable { sessions.swipeUp(velocity: .slow) }
        XCTAssertTrue(review.isHittable)
        XCTAssertFalse(sessions.buttons["Allow"].exists)
        review.tap()
        let card = app.descendants(matching: .any)["pending-request"]
        XCTAssertTrue(card.waitForExistence(timeout: 5))
        let ending = card.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS 'save the results to review.txt?'")).firstMatch
        XCTAssertTrue(ending.exists)
        XCTAssertTrue(card.buttons["Allow"].isEnabled)
    }

    @MainActor
    func testMultilineEditorPreservesPrefillAndAcceptsAnExplicitEmptyAnswer() {
        let app = launch("editor")
        let review = app.buttons["Review and answer"]
        XCTAssertTrue(review.waitForExistence(timeout: 10))
        review.tap()
        let answer = app.descendants(matching: .any)["request-answer"].firstMatch
        XCTAssertTrue(answer.waitForExistence(timeout: 5))
        XCTAssertEqual(answer.value as? String, "Release notes\n\nFix login after a session expires.")
        app.buttons["Clear answer"].tap()
        let submit = app.buttons["Submit"]
        XCTAssertTrue(submit.isEnabled)
        submit.tap()
        XCTAssertTrue(submit.waitForNonExistence(timeout: 5))
        XCTAssertFalse(review.exists)
    }
}
