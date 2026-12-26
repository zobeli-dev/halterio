package dev.halterio.android.link

import dev.halterio.android.model.FolderListing
import dev.halterio.android.model.RemoteDrive
import dev.halterio.android.model.RemotePath
import kotlinx.coroutines.delay
import kotlinx.serialization.json.JsonObject
import java.util.UUID

// Adding a project from the phone (docs/design/mobile-app.md §4.5b):
// what the desktop's add-project flow sends. `ListFolders` / `ListDrives`
// browse the computer, `CloneRepo` clones there, and `Mutate createSpace`
// makes a folder a project. Each needs the pairing's `workspace` scope; a WSL
// distro is named with `targetDeviceId` and the computer forwards. Port of the
// iOS `Link/LiveBackend+Projects.swift`.

/** The connection to a computer, or a sentence saying it isn't there. */
private fun LiveBackend.projectConnection(hostId: String): HostConnection =
    connections[hostId] ?: throw LiveException("That computer can’t be reached right now.")

internal suspend fun LiveBackend.listFolders(hostId: String, computerId: String?, path: String?): FolderListing {
    val connection = projectConnection(hostId)
    val json = connection.call("ListFolders", "path" to path, "targetDeviceId" to computerId)
    return FolderListing.decode(json) ?: throw LiveException("${connection.host.name} answered the folder list oddly.")
}

internal suspend fun LiveBackend.listDrives(hostId: String, computerId: String?): List<RemoteDrive> =
    RemoteDrive.decode(projectConnection(hostId).call("ListDrives", "targetDeviceId" to computerId))

internal suspend fun LiveBackend.addFolderProject(hostId: String, computerId: String?, path: String, isRepo: Boolean): String {
    val connection = projectConnection(hostId)
    return connection.addSpace(path, computerId ?: connection.id, isRepo)
}

internal suspend fun LiveBackend.cloneAsProject(hostId: String, computerId: String?, url: String, parent: String?): String {
    val connection = projectConnection(hostId)
    connection.allowCloudRepo(url)
    val json = connection.call(
        "CloneRepo", "url" to url, "parent" to parent, "targetDeviceId" to computerId,
        // In the computer's own folder for clones: `acme/app` beside `me/app`, not refused.
        "ownerFallback" to (parent == null),
    )
    val path = (runCatching { parseJson(json) }.getOrNull() as? JsonObject)?.str("path")?.takeIf { it.isNotEmpty() }
        ?: throw LiveException("${connection.host.name} answered the clone oddly.")
    return connection.addSpace(path, computerId ?: connection.id, isRepo = true)
}

/** The project at `path` on `deviceId` (this computer or a distro it relays): the one it has, else a new one. Its id. */
internal suspend fun HostConnection.addSpace(path: String, deviceId: String, isRepo: Boolean): String {
    fun known(): WireSpace? =
        spaces.values.filter { !it.deleted && it.deviceId == deviceId && RemotePath.same(it.path, path) }.minByOrNull { it.id }
    known()?.let { return it.id }
    val minted = UUID.randomUUID().toString().lowercase()
    call("Mutate", "op" to "createSpace", "spaceId" to minted, "deviceId" to deviceId, "path" to path, "gitDetected" to isRepo)
    // A project already at that path keeps its id: use the row the computer shows once it does.
    repeat(25) {
        known()?.let { return it.id }
        delay(200)
    }
    return minted
}
