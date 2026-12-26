import Foundation

// Mirrors of `halterio_proto::entities` change-request types, as the engine
// sends them for `GetChangeRequest` (camelCase JSON). Every field tolerates
// absence like the Rust side's `#[serde(default)]`, so older engines decode.

struct ChangeRequestActor: Codable, Hashable, Sendable {
    var login = ""

    init(login: String = "") { self.login = login }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        login = try c.lenient(.login, "")
    }
}

/// `change_request_assessment::CiState`; unknown strings decode as `.unknown`.
enum CiState: String, Codable, Hashable, Sendable {
    case noChecks, pending, passed, skipped, failed, unknown

    init(from decoder: Decoder) throws {
        self = CiState(rawValue: (try? decoder.singleValueContainer().decode(String.self)) ?? "") ?? .unknown
    }

    var label: String {
        switch self {
        case .unknown: "CI unavailable"
        case .noChecks: "No checks reported"
        case .pending: "CI pending"
        case .passed: "CI passed"
        case .skipped: "CI skipped"
        case .failed: "CI failing"
        }
    }
}

struct ChangeRequestCI: Codable, Hashable, Sendable {
    var state = CiState.unknown
    var totalCount = 0

    init(state: CiState = .unknown, totalCount: Int = 0) {
        self.state = state
        self.totalCount = totalCount
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        state = try c.lenient(.state, .unknown)
        totalCount = try c.lenient(.totalCount, 0)
    }

    /// `ChangeRequestCi::from_checks`.
    static func from(checks: [ChangeRequestCheck]) -> Self {
        let statuses = checks.map(\.status)
        let state: CiState = if checks.isEmpty {
            .noChecks
        } else if statuses.contains(where: ChangeRequestCheck.failed) {
            .failed
        } else if statuses.contains(where: { !["SUCCESS", "NEUTRAL", "SKIPPED"].contains($0) }) {
            .pending
        } else if statuses.allSatisfy({ ["NEUTRAL", "SKIPPED"].contains($0) }) {
            .skipped
        } else {
            .passed
        }
        return Self(state: state, totalCount: checks.count)
    }
}

struct ChangeRequestCheck: Codable, Hashable, Sendable, Identifiable {
    var name = ""
    var context = ""
    var rawStatus = ""
    var conclusion = ""
    var state = ""
    var detailsUrl = ""
    var targetUrl = ""

    var id: String { displayName + link }

    enum CodingKeys: String, CodingKey {
        case name, context, conclusion, state, detailsUrl, targetUrl
        case rawStatus = "status"
    }

    init(name: String, rawStatus: String = "COMPLETED", conclusion: String, detailsUrl: String = "") {
        self.name = name
        self.rawStatus = rawStatus
        self.conclusion = conclusion
        self.detailsUrl = detailsUrl
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        name = try c.lenient(.name, "")
        context = try c.lenient(.context, "")
        rawStatus = try c.lenient(.rawStatus, "")
        conclusion = try c.lenient(.conclusion, "")
        state = try c.lenient(.state, "")
        detailsUrl = try c.lenient(.detailsUrl, "")
        targetUrl = try c.lenient(.targetUrl, "")
    }

    /// `check_status`: the first of conclusion, state, status that's set.
    var status: String {
        [conclusion, state, rawStatus].first { !$0.isEmpty }?.uppercased() ?? ""
    }

    static func failed(_ status: String) -> Bool {
        ["FAILURE", "ERROR", "TIMED_OUT", "ACTION_REQUIRED", "CANCELLED", "STARTUP_FAILURE"].contains(status)
    }

    enum Outcome { case passed, failed, skipped, pending }

    var outcome: Outcome {
        let status = status
        if Self.failed(status) { return .failed }
        if status == "SUCCESS" { return .passed }
        if status == "NEUTRAL" || status == "SKIPPED" { return .skipped }
        return .pending
    }

    var displayName: String { name.isEmpty ? context : name }
    var link: String { detailsUrl.isEmpty ? targetUrl : detailsUrl }
}

struct ChangeRequestComment: Codable, Hashable, Sendable, Identifiable {
    var id = ""
    var url = ""
    var viewerDidAuthor = false
    var author = ChangeRequestActor()
    var body = ""
    /// Reviews: `APPROVED`, `CHANGES_REQUESTED`, `COMMENTED`, …; empty for comments.
    var state = ""
    var createdAt = ""
    var submittedAt = ""

    init(id: String, author: String, body: String, state: String = "", createdAt: String, viewerDidAuthor: Bool = false) {
        self.id = id
        self.author = ChangeRequestActor(login: author)
        self.body = body
        self.state = state
        self.createdAt = createdAt
        self.viewerDidAuthor = viewerDidAuthor
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.lenient(.id, "")
        url = try c.lenient(.url, "")
        viewerDidAuthor = try c.lenient(.viewerDidAuthor, false)
        author = try c.lenient(.author, ChangeRequestActor())
        body = try c.lenient(.body, "")
        state = try c.lenient(.state, "")
        createdAt = try c.lenient(.createdAt, "")
        submittedAt = try c.lenient(.submittedAt, "")
    }

    var date: Date? {
        ChangeRequestDetail.parseDate(submittedAt.isEmpty ? createdAt : submittedAt)
    }
}

struct ChangeRequestReviewThread: Codable, Hashable, Sendable, Identifiable {
    var id = ""
    var isResolved = false
    var isOutdated = false
    var path = ""
    var line: Int?
    var originalLine: Int?
    var comments: [ChangeRequestComment] = []

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.lenient(.id, "")
        isResolved = try c.lenient(.isResolved, false)
        isOutdated = try c.lenient(.isOutdated, false)
        path = try c.lenient(.path, "")
        line = try c.decodeIfPresent(Int.self, forKey: .line)
        originalLine = try c.decodeIfPresent(Int.self, forKey: .originalLine)
        comments = try c.lenient(.comments, [])
    }
}

struct ChangeRequestFile: Codable, Hashable, Sendable, Identifiable {
    var path = ""
    var additions = 0
    var deletions = 0
    var id: String { path }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        path = try c.lenient(.path, "")
        additions = try c.lenient(.additions, 0)
        deletions = try c.lenient(.deletions, 0)
    }
}

/// `GetChangeRequest`'s reply (`ChangeRequestDetail`).
struct ChangeRequestDetail: Codable, Hashable, Sendable {
    var title = ""
    var body = ""
    var url = ""
    var number = 0
    var author = ChangeRequestActor()
    var baseRefName = ""
    var baseRefOid = ""
    var headRefName = ""
    var headRefOid = ""
    var ci = ChangeRequestCI()
    var viewerDidAuthor: Bool?
    var viewerReviewRequested: Bool?
    /// `OPEN`, `CLOSED`, `MERGED`.
    var state = ""
    var isDraft = false
    /// `APPROVED`, `CHANGES_REQUESTED`, `REVIEW_REQUIRED`, or empty.
    var reviewDecision = ""
    /// `MERGEABLE`, `CONFLICTING`, `UNKNOWN`.
    var mergeable = ""
    var additions = 0
    var deletions = 0
    var changedFiles: Int?
    var comments: [ChangeRequestComment] = []
    var reviews: [ChangeRequestComment] = []
    /// nil means unavailable, not "no feedback".
    var reviewThreads: [ChangeRequestReviewThread]?
    var files: [ChangeRequestFile] = []
    var statusCheckRollup: [ChangeRequestCheck] = []
    var viewerLogin: String?

    init() {}

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        title = try c.lenient(.title, "")
        body = try c.lenient(.body, "")
        url = try c.lenient(.url, "")
        number = try c.lenient(.number, 0)
        author = try c.lenient(.author, ChangeRequestActor())
        baseRefName = try c.lenient(.baseRefName, "")
        baseRefOid = try c.lenient(.baseRefOid, "")
        headRefName = try c.lenient(.headRefName, "")
        headRefOid = try c.lenient(.headRefOid, "")
        ci = try c.lenient(.ci, ChangeRequestCI())
        viewerDidAuthor = try c.decodeIfPresent(Bool.self, forKey: .viewerDidAuthor)
        viewerReviewRequested = try c.decodeIfPresent(Bool.self, forKey: .viewerReviewRequested)
        state = try c.lenient(.state, "")
        isDraft = try c.lenient(.isDraft, false)
        reviewDecision = try c.lenient(.reviewDecision, "")
        mergeable = try c.lenient(.mergeable, "")
        additions = try c.lenient(.additions, 0)
        deletions = try c.lenient(.deletions, 0)
        changedFiles = try c.decodeIfPresent(Int.self, forKey: .changedFiles)
        comments = try c.lenient(.comments, [])
        reviews = try c.lenient(.reviews, [])
        reviewThreads = try c.decodeIfPresent([ChangeRequestReviewThread].self, forKey: .reviewThreads)
        files = try c.lenient(.files, [])
        statusCheckRollup = try c.lenient(.statusCheckRollup, [])
        viewerLogin = try c.decodeIfPresent(String.self, forKey: .viewerLogin)
    }

    // MARK: Derived

    enum Lifecycle { case open, draft, merged, closed }

    var lifecycle: Lifecycle {
        switch state.uppercased() {
        case "MERGED": .merged
        case "CLOSED": .closed
        default: isDraft ? .draft : .open
        }
    }

    var isOpen: Bool { lifecycle == .open || lifecycle == .draft }

    /// `owner/name` from the URL (`pull_request_handoff::repository`).
    var repository: String {
        url.split(separator: "/", omittingEmptySubsequences: false).dropFirst(3).prefix(2).joined(separator: "/")
    }

    /// `changed_file_count`: the uncapped total when the provider sent it.
    var changedFileCount: Int { changedFiles ?? files.count }

    /// `Facts::from_detail`: derive CI from the checks when the rollup is unknown.
    var effectiveCI: ChangeRequestCI {
        ci.state == .unknown && !statusCheckRollup.isEmpty ? .from(checks: statusCheckRollup) : ci
    }

    enum Mergeability { case mergeable, conflicting, unknown }

    var mergeability: Mergeability {
        switch mergeable.uppercased() {
        case "MERGEABLE": .mergeable
        case "CONFLICTING": .conflicting
        default: .unknown
        }
    }

    enum ReviewDecision { case approved, changesRequested, reviewRequired, unknown }

    var decision: ReviewDecision {
        switch reviewDecision.uppercased() {
        case "APPROVED": .approved
        case "CHANGES_REQUESTED": .changesRequested
        case "REVIEW_REQUIRED": .reviewRequired
        default: .unknown
        }
    }

    /// The latest review state per reviewer, newest first.
    var reviewers: [(login: String, state: String)] {
        var latest: [String: (String, Date)] = [:]
        for review in reviews where !review.author.login.isEmpty && review.state != "COMMENTED" && review.state != "PENDING" {
            let date = review.date ?? .distantPast
            if latest[review.author.login].map({ date >= $0.1 }) ?? true {
                latest[review.author.login] = (review.state, date)
            }
        }
        return latest.sorted { $0.value.1 > $1.value.1 }.map { ($0.key, $0.value.0) }
    }

    /// Conversation, reviews and inline thread comments, oldest first.
    var activity: [ActivityItem] {
        var items = comments.map { ActivityItem(comment: $0, kind: .comment) }
        items += reviews.filter { !$0.body.isEmpty || $0.state != "COMMENTED" }.map { ActivityItem(comment: $0, kind: .review) }
        for thread in reviewThreads ?? [] {
            items += thread.comments.map {
                ActivityItem(comment: $0, kind: .inline(path: thread.path, line: thread.line ?? thread.originalLine, resolved: thread.isResolved))
            }
        }
        return items.sorted { ($0.comment.date ?? .distantPast) < ($1.comment.date ?? .distantPast) }
    }

    /// The newest activity, for "Updated …" when no list item says otherwise.
    var lastActivity: Date? { activity.compactMap(\.comment.date).max() }

    static func parseDate(_ text: String) -> Date? {
        guard !text.isEmpty else { return nil }
        if let date = try? Date(text, strategy: .iso8601) { return date }
        return try? Date(text, strategy: Date.ISO8601FormatStyle(includingFractionalSeconds: true))
    }
}

struct ActivityItem: Identifiable, Hashable, Sendable {
    enum Kind: Hashable, Sendable {
        case comment
        case review
        case inline(path: String, line: Int?, resolved: Bool)
    }

    var comment: ChangeRequestComment
    var kind: Kind
    var id: String { comment.id + "\(kind)" }
}

// MARK: Assessment (`change_request_assessment::Facts::assess`)

struct ChangeRequestAssessment: Sendable {
    enum Blocker: String, Sendable { case failingCI = "CI failing", changesRequested = "Changes requested", mergeConflicts = "Merge conflicts" }

    var blockers: [Blocker] = []
    var missing: [String] = []
    var handoffs: [PullRequestHandoff] = []

    init(_ detail: ChangeRequestDetail) {
        let ci = detail.effectiveCI
        if !Self.validHead(detail.headRefOid) { missing.append("Current commit unavailable") }
        if ci.state == .unknown { missing.append("CI unavailable") }
        if detail.mergeability == .unknown { missing.append("Mergeability unknown") }
        if detail.decision == .unknown { missing.append("No review decision reported") }
        if detail.viewerDidAuthor == nil || detail.viewerReviewRequested == nil {
            missing.append("Your relationship to this PR is unavailable")
        }
        if detail.isOpen {
            if ci.state == .failed {
                blockers.append(.failingCI)
                handoffs.append(.fixChecks)
            }
            if detail.decision == .changesRequested {
                blockers.append(.changesRequested)
                handoffs.append(.addressFeedback)
            }
            if detail.mergeability == .conflicting {
                blockers.append(.mergeConflicts)
                handoffs.append(.resolveConflicts)
            }
            if detail.lifecycle != .draft {
                handoffs.append(.review)
            }
        }
    }

    static func validHead(_ head: String) -> Bool {
        head.count == 40 && head.allSatisfy(\.isHexDigit)
    }
}

// MARK: Lenient decoding

extension KeyedDecodingContainer {
    /// The value, or `fallback` when the key is absent or null (serde `default`).
    func lenient<T: Decodable>(_ key: Key, _ fallback: T) throws -> T {
        try decodeIfPresent(T.self, forKey: key) ?? fallback
    }
}
