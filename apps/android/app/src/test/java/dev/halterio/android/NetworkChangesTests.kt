package dev.halterio.android

import dev.halterio.android.link.NetworkChanges
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class NetworkChangesTests {
    @Test fun onlyAnotherNetworkOrOneThatCameBackIsAChange() {
        val changes = NetworkChanges()
        assertFalse("the first one", changes.isChange("100"))
        assertFalse(changes.isChange("100"))
        assertTrue(changes.isChange("101"))
        assertFalse(changes.isChange(null))
        assertTrue("back after none", changes.isChange("101"))
        assertFalse(changes.isChange("101"))
    }

    @Test fun aNetworkAfterStartingWithoutOneIsAChange() {
        val changes = NetworkChanges()
        assertFalse(changes.isChange(null))
        assertTrue(changes.isChange("100"))
    }
}
