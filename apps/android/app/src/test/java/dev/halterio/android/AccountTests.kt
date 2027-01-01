package dev.halterio.android

import dev.halterio.android.account.AccountStore
import dev.halterio.android.account.HalterioEdge
import dev.halterio.android.account.Sealer
import dev.halterio.android.account.StoredAccount
import dev.halterio.android.link.LiveMapping
import dev.halterio.android.link.PairedHost
import dev.halterio.android.link.Wire
import dev.halterio.android.link.WireAgentAccounts
import dev.halterio.android.link.WireAgentLogin
import dev.halterio.android.link.WireAgentLoginPoll
import dev.halterio.android.link.WireCloudComputers
import dev.halterio.android.link.parseJson
import dev.halterio.android.model.AccountInfo
import dev.halterio.android.model.CloudAction
import dev.halterio.android.model.CloudMachine
import dev.halterio.android.model.DemoBackend
import dev.halterio.android.model.DemoData
import dev.halterio.android.model.Harness
import dev.halterio.android.model.HostKind
import dev.halterio.android.model.LinkPath
import dev.halterio.android.model.LinkState
import dev.halterio.android.model.Scope
import dev.halterio.android.model.ScopeSource
import dev.halterio.android.model.Workspace
import dev.halterio.android.model.accountCloudComputer
import dev.halterio.android.model.accountComputer
import dev.halterio.android.model.addCloudComputer
import dev.halterio.android.model.cloudHost
import dev.halterio.android.model.cloudPlaceName
import dev.halterio.android.model.listedHosts
import java.io.File
import java.nio.file.Files
import java.time.Instant
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.serialization.json.JsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

private fun demoFile(name: String): String? = File("../../ios/Halterio/Resources/Demo/$name").takeIf(File::exists)?.readText()

private fun obj(json: String) = parseJson(json) as JsonObject

/** The wire shapes the signed-in account reads: Halterio's own replies and a computer's agent sign-ins. */
class AccountWireTests {
    @Test fun theCloudListSaysHowManyAndWhichSizes() {
        val list = WireCloudComputers.decode(obj(demoFile("cloud-computers.json")!!))
        assertTrue(list.available)
        assertEquals(4, list.limit)
        assertEquals(listOf("default", "large"), list.machines.map { it.id })
        assertEquals(WireCloudComputers.Machine("large", 8, 16), list.machines[1])
        assertEquals(listOf("ready", "stopped"), list.computers.map { it.state })
        // A computer's own `CloudComputers` reply has neither.
        val through = WireCloudComputers.decode(obj("""{"computers":[{"id":"cc-1"}],"available":true}"""))
        assertEquals(0, through.limit)
        assertTrue(through.machines.isEmpty())
        assertEquals("Cloud computer", through.computers.single().name)
        // A size without its numbers still lists; one without an id doesn't.
        val odd = WireCloudComputers.decode(obj("""{"machines":[{"id":"xlarge"},{"vcpu":2}]}"""))
        assertEquals(listOf(WireCloudComputers.Machine("xlarge", 0, 0)), odd.machines)
        assertFalse(odd.available)
    }

    /** A pairing with a Cloud computer goes only on an answer about what the account has. */
    @Test fun onlySomeListsSayWhatIsLeft() {
        fun says(json: String) = WireCloudComputers.decode(obj(json)).saysWhatIsLeft
        assertTrue(says("""{"computers":[],"available":true}"""))
        assertTrue(says("""{"computers":[],"available":false,"nothingLeft":true}"""))
        assertFalse(says("""{"computers":[],"available":false,"nothingLeft":false}"""))
    }

    @Test fun agentAccountsSayWhoIsSignedIn() {
        val accounts = WireAgentAccounts.decode(
            obj(
                """
                {"accounts":[
                  {"id":"a1","harness":"claude-code","email":"dani@example.dev","planLabel":"Max","active":true,"usageWindows":[]},
                  {"id":"a2","harness":"codex","displayName":"Dani","active":false},
                  {"id":"a3","harness":"codex","email":"","active":true},
                  {"harness":"pi"}
                ],"warnings":[]}
                """,
            ),
        ).accounts.map { it.model }
        assertEquals(listOf("a1", "a2", "a3"), accounts.map { it.id })
        assertEquals(Harness.ClaudeCode, accounts[0].harness)
        assertEquals("dani@example.dev · Max", accounts[0].label)
        assertTrue(accounts[0].active)
        assertEquals(Harness.Codex, accounts[1].harness)
        assertEquals("Dani", accounts[1].label)
        assertFalse(accounts[1].active)
        // Nothing to call it by: the row says "Signed in".
        assertEquals("", accounts[2].label)
        assertTrue(WireAgentAccounts.decode(obj("{}")).accounts.isEmpty())
    }

    @Test fun aBrowserSignInOpensItsPastePageOnThePhone() {
        // Claude Code: the loopback callback is on the computer, so the phone opens the page that shows a code.
        val claude = WireAgentLogin.decode(
            obj("""{"loginId":"l1","url":"https://claude.ai/oauth?redirect=localhost","mode":"browser","callbackPort":54545,"pasteUrl":"https://claude.ai/oauth?paste=1"}"""),
        )!!
        assertEquals("https://claude.ai/oauth?paste=1", claude.page)
        assertNull(claude.userCode)
        // No paste page: the only one there is.
        assertEquals("https://x.dev/a", WireAgentLogin.decode(obj("""{"loginId":"l2","url":"https://x.dev/a","mode":"browser"}"""))!!.page)
        // Codex's device code: its own page, whatever else is there.
        val codex = WireAgentLogin.decode(
            obj("""{"loginId":"l3","url":"https://auth.openai.com/device","mode":"deviceCode","userCode":"ABCD-1234","pasteUrl":"https://nope"}"""),
        )!!
        assertEquals("https://auth.openai.com/device", codex.page)
        assertEquals("ABCD-1234", codex.userCode)
        assertNull(WireAgentLogin.decode(obj("""{"url":"https://x.dev"}""")))

        assertEquals("pending", WireAgentLoginPoll.decode(obj("{}")).status)
        val failed = WireAgentLoginPoll.decode(obj("""{"status":"error","message":"The code expired."}"""))
        assertEquals("error" to "The code expired.", failed.status to failed.message)
    }

    @Test fun aPublicAddressIsTheInternet() {
        assertEquals(LinkPath.Internet, LiveMapping.linkPath("wss://m-6f1d2a90-28655.on.boat.dev"))
        assertEquals(LinkPath.Internet, LiveMapping.linkPath("ws://127.0.0.1:28655"))
        assertEquals(LinkPath.Loopback, LiveMapping.linkPath("127.0.0.1:28655"))
        assertEquals("Halterio account", LinkPath.Relay.label)
    }
}

/** What the phone keeps: pairings (with the Cloud computer they belong to) and the account. */
class AccountStorageTests {
    private val key = byteArrayOf(1, 2, 3, 4)

    @Test fun aPairingRemembersItsCloudComputer() {
        val paired = PairedHost(
            "dev-1", "Cloud computer", key, "c1d0-88a2-4be7-93f5", listOf("wss://m-1.on.boat.dev"), listOf("observe", "drive"),
            Instant.parse("2026-11-15T10:00:00Z"), cloudComputerId = "cc-6f1d",
        )
        val json = Wire.element(paired.encode()).toString()
        assertTrue(json, json.contains("\"cloudComputerId\":\"cc-6f1d\""))
        assertEquals(paired, PairedHost.decode(obj(json)))
    }

    @Test fun pairingsStoredBeforeTheAccountStillDecode() {
        // What the app wrote before MC2: no `cloudComputerId`.
        val old = """{"id":"studio","name":"Studio","hostKey":"AQIDBA==","fingerprint":"43e3-ee79-7d20-fc3d",
            "addresses":["100.96.31.50:28655"],"scopes":["observe"],"pairedAt":"2026-11-03T09:00:00Z"}"""
        val host = PairedHost.decode(obj(old))!!
        assertNull(host.cloudComputerId)
        assertEquals("Studio", host.name)
        assertTrue(host.hostKey.contentEquals(key))
        // And a paired-by-hand computer writes none.
        assertFalse(Wire.element(host.encode()).toString().contains("cloudComputerId"))
    }

    private val info = AccountInfo("user_01", "dani@example.dev", "Dani Example", "org_01", "Example")

    @Test fun theStoredAccountRoundTrips() {
        val stored = StoredAccount(info, "access.one", "refresh-one")
        assertEquals(stored, StoredAccount.decode(stored.encode()))
        // No name on the account: the address is what it goes by.
        val nameless = stored.copy(info = info.copy(name = null))
        assertEquals(nameless, StoredAccount.decode(nameless.encode()))
        assertEquals("dani@example.dev", nameless.info.label)
        assertEquals("Dani Example", stored.info.label)
        assertNull(StoredAccount.decode("not json"))
        assertNull(StoredAccount.decode("""{"info":{"userId":"u","workspaceId":"o"},"accessToken":"a"}"""))
    }

    /** Stands in for the Keystore: reversible, and not plain text. */
    private object Flip : Sealer {
        override fun seal(plain: ByteArray) = byteArrayOf(7) + plain.map { (it.toInt() xor 0x5A).toByte() }
        override fun open(sealed: ByteArray): ByteArray? =
            if (sealed.firstOrNull() != 7.toByte()) null else sealed.drop(1).map { (it.toInt() xor 0x5A).toByte() }.toByteArray()
    }

    @Test fun theStoreKeepsARotatedPairWithItsAccount() {
        val directory = Files.createTempDirectory("halterio-account").toFile()
        try {
            val store = AccountStore(directory, Flip)
            assertNull(store.load())
            // A rotation with nobody signed in stores nothing.
            store.update("access.x", "refresh-x")
            assertNull(store.load())

            store.save(StoredAccount(info, "access.one", "refresh-one"))
            store.update("access.two", "refresh-two")
            // Read back by a new store, as after a relaunch.
            val loaded = AccountStore(directory, Flip).load()!!
            assertEquals(info, loaded.info)
            assertEquals("access.two" to "refresh-two", loaded.accessToken to loaded.refreshToken)
            // Sealed on disk: the token isn't there to read.
            assertFalse(File(directory, "account.bin").readBytes().toString(Charsets.ISO_8859_1).contains("refresh-two"))

            // A file this phone's key can't open (restored from elsewhere) is no account.
            File(directory, "account.bin").writeBytes(byteArrayOf(1, 2, 3))
            assertNull(store.load())

            store.save(StoredAccount(info, "a", "r"))
            store.clear()
            assertNull(store.load())
        } finally {
            directory.deleteRecursively()
        }
    }

    @Test fun onlyADebugBuildTakesAnotherEdge() {
        val rig = HalterioEdge.resolve("http://127.0.0.1:27840", "rig-user@rig-org", debug = true)
        assertEquals("http://127.0.0.1:27840", rig.url)
        assertEquals(HalterioEdge.DevAccount("rig-user", "rig-org"), rig.devAccount)
        // The extras can come from any app: a release build ignores them.
        val release = HalterioEdge.resolve("http://127.0.0.1:27840", "rig-user@rig-org", debug = false)
        assertEquals(HalterioEdge(HalterioEdge.PRODUCTION), release)
        assertEquals(HalterioEdge(HalterioEdge.PRODUCTION), HalterioEdge.resolve(null, null, debug = true))
        assertEquals(HalterioEdge(HalterioEdge.PRODUCTION), HalterioEdge.resolve("", "no-at-sign", debug = true))
        assertNull(HalterioEdge.resolve(null, "@org", debug = true).devAccount)
        assertNull(HalterioEdge.resolve(null, "user@", debug = true).devAccount)
    }
}

/** The demo signed in to its Halterio account (MC2). Mirrors the iOS demo's `DemoData.signIn`. */
@OptIn(ExperimentalCoroutinesApi::class)
class AccountDemoTests {
    private val dispatcher = StandardTestDispatcher()
    private fun demo(signedIn: Boolean = true): Workspace =
        DemoBackend.makeWorkspace(speed = 0.0, resource = ::demoFile, scope = CoroutineScope(dispatcher), signedIn = signedIn)
    private fun settle() = dispatcher.scheduler.advanceUntilIdle()

    @Test fun signedOutThereIsNoAccountCloud() {
        val workspace = demo(signedIn = false)
        assertNull(workspace.accountCloud)
        assertEquals(listOf("studio", "air", "build-box"), workspace.hosts.map { it.id })
        assertEquals(workspace.hosts, workspace.listedHosts)
        assertTrue(workspace.hosts.all { it.paired && !it.onAccount && !it.isCloudComputer })
    }

    @Test fun signingInAddsTheAccountsComputers() {
        val workspace = demo()
        assertEquals(listOf("studio", "air", "build-box", "mini", "cloud-1"), workspace.hosts.map { it.id })
        // Studio is paired and on the account; Air only paired.
        val studio = workspace.host("studio")!!
        assertTrue(studio.paired && studio.onAccount)
        assertFalse(workspace.host("air")!!.onAccount)
        // The Mac mini is reached through the account alone, with an unconfirmed phone grant.
        val mini = workspace.host("mini")!!
        assertFalse(mini.paired)
        assertTrue(mini.onAccount)
        assertEquals(LinkState.Connected(LinkPath.Relay, 92), mini.link)
        assertEquals(listOf(Scope.Observe, Scope.Drive, Scope.Review, Scope.Cloud), mini.scopes)
        assertEquals(ScopeSource.AccountDefault, mini.scopeSource)
        assertEquals(ScopeSource.Pairing, studio.scopeSource)
        assertEquals("", mini.fingerprint)
        // The running Cloud computer is one the phone reaches itself.
        val cloud = workspace.host("cloud-1")!!
        assertEquals(HostKind.Cloud, cloud.kind)
        assertTrue(cloud.isCloudComputer)
        assertEquals("Cloud computer", cloud.name)
        assertEquals(LinkPath.Internet, (cloud.link as LinkState.Connected).path)
        assertEquals(ScopeSource.Host, cloud.scopeSource)
        assertEquals(listOf(Scope.Observe, Scope.Drive, Scope.Review, Scope.Workspace), cloud.scopes)
        assertEquals(cloud, workspace.cloudHost(cloud.cloudComputerId!!))
        assertEquals("ready", workspace.accountComputer(cloud)!!.state)
        assertNull(workspace.accountComputer(studio))
    }

    @Test fun theAccountListsItsCloudComputers() {
        val cloud = demo().accountCloud!!
        assertTrue(cloud.available && cloud.loaded)
        assertEquals(listOf("Cloud computer", "Cloud computer 2"), cloud.computers.map { it.name })
        assertEquals(4, cloud.limit)
        assertTrue(cloud.canAdd)
        // The number counts only at an edge from before "How agents use Cloud".
        assertTrue(cloud.copy(limit = 2).canAdd)
        assertFalse(cloud.copy(limit = 2, agentUse = null).canAdd)
        assertFalse(cloud.copy(available = false).canAdd)
        assertEquals(listOf(CloudMachine("default", 4, 8), CloudMachine("large", 8, 16)), cloud.machines)
        assertEquals("Standard · 4 vCPU · 8 GB", cloud.machines[0].let { "${it.title} · ${it.detail}" })
        assertEquals("Large", cloud.machines[1].title)
        assertEquals("Extra large", CloudMachine("xlarge", 16, 32).title)
        assertEquals("Dani Demo", DemoData.account.label)
    }

    @Test fun itsSessionsAreTheCloudComputersOwn() {
        val workspace = demo()
        val billing = workspace.thread("cloud-billing")!!
        assertEquals("cloud-1", billing.hostId)
        assertNull(billing.computerId)
        assertTrue(billing.onCloudComputer)
        assertEquals("Cloud computer", workspace.cloudPlaceName(billing))
        // The stopped one's session still comes through Studio.
        val flaky = workspace.thread("cloud-flaky")!!
        assertEquals("studio" to "cloud-2", flaky.hostId to flaky.computerId)
        // Signed out there is no Cloud, so neither session is listed.
        assertNull(demo(signedIn = false).thread("cloud-billing"))
        assertNull(demo(signedIn = false).thread("cloud-flaky"))
    }

    @Test fun theComputersTabLeavesOutCloudComputersThePhoneReaches() {
        val workspace = demo()
        assertEquals(listOf("studio", "air", "build-box", "mini"), workspace.listedHosts.map { it.id })
        assertNotNull(workspace.host("cloud-1"))
    }

    @Test fun stoppingAndStartingACloudComputer() = runBlocking {
        val workspace = demo()
        val id = workspace.host("cloud-1")!!.cloudComputerId!!
        workspace.accountCloudComputer(CloudAction.Stop, id)
        // The step shows at once.
        assertEquals("stopping", workspace.accountCloud!!.computers.first { it.id == id }.state)
        settle()
        assertEquals("stopped", workspace.accountCloud!!.computers.first { it.id == id }.state)
        assertFalse(workspace.host("cloud-1")!!.link.isOnline)
        assertNull(workspace.cloudErrors[id])

        workspace.accountCloudComputer(CloudAction.Start, id)
        assertEquals("starting", workspace.accountCloud!!.computers.first { it.id == id }.state)
        settle()
        assertEquals("ready", workspace.accountCloud!!.computers.first { it.id == id }.state)
        assertTrue(workspace.host("cloud-1")!!.link.isOnline)
    }

    @Test fun addingACloudComputerSetsItUp() = runBlocking {
        val workspace = demo()
        workspace.accountCloud = workspace.accountCloud!!.copy(limit = 3)
        assertNull(workspace.addCloudComputer("large"))
        val added = workspace.accountCloud!!.computers.last()
        assertEquals("Cloud computer 3" to "provisioning", added.name to added.state)
        assertEquals("Large", added.sizeLabel)
        assertTrue(added.status.busy)
        settle()
        assertEquals("ready", workspace.accountCloud!!.computers.last().state)
        // Nothing to add to without an account.
        val signedOut = demo(signedIn = false)
        signedOut.addCloudComputer(null)
        assertNull(signedOut.accountCloud)
    }

    @Test fun agentsSignInOnTheCloudComputer() = runBlocking {
        val workspace = demo()
        // Claude Code is signed in, Codex isn't.
        assertEquals(listOf(Harness.ClaudeCode), workspace.agentAccounts("cloud-1").map { it.harness })
        assertEquals("dani@halterio-demo.dev · Max", workspace.agentAccounts("cloud-1").single().label)
        // Codex shows a code to type on its page, and lands by itself.
        val codex = workspace.startAgentLogin("cloud-1", Harness.Codex)
        assertFalse(codex.takesPastedCode)
        assertEquals("ABCD-1234", codex.userCode)
        assertTrue(workspace.agentLoginFinished("cloud-1", codex.id))
        assertEquals(listOf(Harness.ClaudeCode, Harness.Codex), workspace.agentAccounts("cloud-1").map { it.harness })
        // Claude Code's page shows a code to paste back.
        val claude = workspace.startAgentLogin("cloud-1", Harness.ClaudeCode)
        assertTrue(claude.takesPastedCode)
        workspace.completeAgentLogin("cloud-1", claude.id, "pasted-code")
        workspace.cancelAgentLogin("cloud-1", claude.id)
    }
}
