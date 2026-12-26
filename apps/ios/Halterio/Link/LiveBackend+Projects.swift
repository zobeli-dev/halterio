import Foundation

// Adding a project from the phone (docs/design/mobile-app.md §4.5b):
// what the desktop's add-project flow sends. `ListFolders` / `ListDrives`
// browse the computer, `CloneRepo` clones there, and `Mutate createSpace`
// makes a folder a project. Each needs the pairing's `workspace` scope; a
// WSL distro is named with `targetDeviceId` and the computer forwards.

extension LiveBackend {
    func folders(hostID: String, computerID: String?, path: String?, in workspace: Workspace) async throws -> FolderListing {
        guard let connection = connection(hostID) else { throw ProjectError.unreachable(workspace.host(hostID)?.name ?? "the computer") }
        let json = try await connection.call("ListFolders", ["path": path, "targetDeviceId": computerID])
        do {
            return try JSONDecoder().decode(FolderListing.self, from: Data(json.utf8))
        } catch {
            throw LiveError("\(connection.host.name) answered the folder list oddly.")
        }
    }

    func drives(hostID: String, computerID: String?, in workspace: Workspace) async throws -> [RemoteDrive] {
        guard let connection = connection(hostID) else { throw ProjectError.unreachable(workspace.host(hostID)?.name ?? "the computer") }
        return RemoteDrive.decode(try await connection.call("ListDrives", ["targetDeviceId": computerID]))
    }

    func addProject(hostID: String, computerID: String?, path: String, isRepo: Bool, in workspace: Workspace) async throws -> String {
        guard let connection = connection(hostID) else { throw ProjectError.unreachable(workspace.host(hostID)?.name ?? "the computer") }
        return try await connection.addSpace(path: path, deviceID: computerID ?? connection.id, isRepo: isRepo)
    }

    func cloneProject(hostID: String, computerID: String?, url: String, parent: String?, in workspace: Workspace) async throws -> String {
        guard let connection = connection(hostID) else { throw ProjectError.unreachable(workspace.host(hostID)?.name ?? "the computer") }
        await connection.allowCloudRepo(url)
        let json = try await connection.call("CloneRepo", [
            "url": url, "parent": parent, "targetDeviceId": computerID,
            // In the computer's own folder for clones: `acme/app` beside
            // `me/app`, not refused.
            "ownerFallback": parent == nil,
        ])
        guard let object = (try? JSONSerialization.jsonObject(with: Data(json.utf8))) as? [String: Any],
              let path = object["path"] as? String, !path.isEmpty else {
            throw LiveError("\(connection.host.name) answered the clone oddly.")
        }
        return try await connection.addSpace(path: path, deviceID: computerID ?? connection.id, isRepo: true)
    }
}

extension HostConnection {
    /// The project at `path` on `deviceID` (this computer or a distro it
    /// relays): the one it has, else a new one. Its id.
    func addSpace(path: String, deviceID: String, isRepo: Bool) async throws -> String {
        let known = { [self] in
            spaces.values
                .filter { !$0.deleted && $0.deviceId == deviceID && RemotePath.same($0.path, path) }
                .min { $0.id < $1.id }
        }
        if let space = known() { return space.id }
        let minted = UUID().uuidString.lowercased()
        _ = try await call("Mutate", [
            "op": "createSpace", "spaceId": minted, "deviceId": deviceID, "path": path, "gitDetected": isRepo,
        ])
        // A project already at that path keeps its id: use the row the
        // computer shows once it does.
        for _ in 0 ..< 25 {
            if let space = known() { return space.id }
            try? await Task.sleep(for: .milliseconds(200))
        }
        return minted
    }
}
