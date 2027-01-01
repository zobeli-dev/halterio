import Foundation

/// A pending answer belongs to one request, never just to a session.
struct RequestDelivery {
    var requestID: String
    var failed = false
}

extension Workspace {
    func isAnswering(_ threadID: String) -> Bool {
        requestDeliveries[threadID]?.failed == false
    }

    func responseError(_ threadID: String) -> String? {
        requestDeliveries[threadID]?.failed == true ? "Couldn’t send your answer. Try again." : nil
    }

    func respond(to threadID: String, _ decision: Decision, requestID: String? = nil, completion: @escaping (Bool) -> Void = { _ in }) {
        guard let thread = thread(threadID), let pending = thread.pending,
              requestID == nil || requestID == pending.id,
              !isAnswering(threadID), host(thread.hostID)?.link.isOnline == true,
              let backend, pending.answers(for: decision) != nil else {
            completion(false)
            return
        }
        requestDeliveries[threadID] = RequestDelivery(requestID: pending.id)
        backend.respond(threadID: threadID, decision: decision, requestID: pending.id, in: self) { [weak self] accepted in
            defer { completion(accepted) }
            // A watch update can replace the prompt while the call is in flight.
            guard let self, let index = self.index(of: threadID),
                  self.threads[index].pending?.id == pending.id else { return }
            if accepted {
                var current = self.threads[index]
                current.pending = nil
                current.indicator = .working
                self.threads[index] = current
            } else {
                self.requestDeliveries[threadID]?.failed = true
            }
        }
    }

    /// Keep a lock-screen action alive until the same delivery finishes.
    func respondNow(to threadID: String, _ decision: Decision, requestID: String? = nil) async -> Bool {
        await withCheckedContinuation { result in
            respond(to: threadID, decision, requestID: requestID) { result.resume(returning: $0) }
        }
    }
}
