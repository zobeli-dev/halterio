package dev.halterio.android

import dev.halterio.android.pairing.PairingCode
import dev.halterio.android.pairing.PairingOffer
import dev.halterio.android.wallpaper.WallpaperAdjustment
import dev.halterio.android.wallpaper.WallpaperEffect
import dev.halterio.android.wallpaper.WallpaperFraming
import dev.halterio.android.wallpaper.WallpaperRaster
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import java.time.Instant
import java.util.Base64
import kotlin.math.abs

/** Cases from `crates/remote/src/offer.rs` tests, so the parser accepts and rejects the same links as the host. */
class PairingOfferTests {
    companion object {
        // `Offer::to_uri` for the Rust test offer: key [3; 32], secret [9; 32].
        private fun b64(byte: Int) = Base64.getUrlEncoder().withoutPadding().encodeToString(ByteArray(32) { byte.toByte() })
        val uri = "halterio://pair?v=1&d=dev-1&n=Daniel%27s%20MacBook%20Pro%20%26%20co&k=${b64(3)}&s=${b64(9)}" +
            "&a=192.168.1.20:28655,%5Bfd7a%3A115c%3Aa1e0%3A%3A1%5D:28655,mac.tail1234.ts.net:28655&e=1800000000"
    }

    @Test fun parsesTheHostsLink() {
        val offer = PairingOffer.parse(uri)
        assertEquals("dev-1", offer.deviceId)
        assertEquals("Daniel's MacBook Pro & co", offer.name)
        assertArrayEquals(ByteArray(32) { 3 }, offer.hostKey)
        assertArrayEquals(ByteArray(32) { 9 }, offer.secret)
        assertEquals(listOf("192.168.1.20:28655", "[fd7a:115c:a1e0::1]:28655", "mac.tail1234.ts.net:28655"), offer.addresses)
        assertEquals(Instant.ofEpochSecond(1_800_000_000), offer.expiresAt)
        assertTrue(offer.isExpired(Instant.ofEpochSecond(1_800_000_000)))
    }

    @Test fun ignoresUnknownParameters() {
        PairingOffer.parse("$uri&future=1")
    }

    @Test fun rejectsWhatTheHostRejects() {
        val bad = listOf(
            uri.replace("v=1", "v=2"),
            uri.replace("&e=", "&e=x"),
            "$uri&d=again",
            uri.replace("&k=", "&k=AAAA"),
            uri.replace("&s=", "&x="),
            uri.replace("halterio://", "https://"),
            uri.replace("192.168.1.20:28655", "192.168.1.20"),
            uri.replace("192.168.1.20:28655", "a b:1"),
            uri.replace("n=Daniel%27s%20MacBook%20Pro%20%26%20co", "n=%0A%20%09"),
            uri.replace("n=Daniel", "n=%FF"),
            uri.replace("n=Daniel", "n=%4"),
            uri.replace("n=Daniel", "n=%+1Daniel"),
            uri + "&" + "x".repeat(PairingOffer.MAX_LENGTH),
        )
        for (link in bad) {
            try {
                PairingOffer.parse(link)
                fail("accepted $link")
            } catch (expected: PairingOffer.ParseException) {
            }
        }
    }
}

class PairingCodeTests {
    @Test fun roundTripsAndForgivesTyping() {
        val code = requireNotNull(PairingCode.parse("7K3M-Q9XZ-2B4H"))
        assertEquals("7K3M-Q9XZ-2B4H", code.toString())
        assertEquals(code, PairingCode.parse("7k3m q9xz 2b4h"))
        // Crockford look-alikes.
        assertEquals(PairingCode.parse("0000-0000-0001"), PairingCode.parse("O000-0000-000I"))
        assertNull(PairingCode.parse("7K3M-Q9XZ-2B4"))
        assertNull(PairingCode.parse("7K3M-Q9XZ-2B4U"))
    }

    @Test fun formatsAsTheUserTypes() {
        assertEquals("7K3M-Q9", PairingCode.format("7k3mq9"))
        assertEquals("7K3M-Q9XZ-2B4H", PairingCode.format("7K3M-Q9XZ-2B4H-EXTRA"))
    }
}

/** The port must keep the desktop's pixel rules (`new_thread_background_effects.rs`). */
class WallpaperEffectTests {
    /** A horizontal ramp, 0 → 255 across `width`, in a warm hue. */
    private fun ramp(width: Int = 48, height: Int = 32): WallpaperRaster {
        val rgba = ByteArray(width * height * 4)
        for (y in 0 until height) for (x in 0 until width) {
            val v = x * 255 / (width - 1)
            val i = (y * width + x) * 4
            rgba[i] = v.toByte(); rgba[i + 1] = (v * 0.6).toInt().toByte(); rgba[i + 2] = (v * 0.4).toInt().toByte(); rgba[i + 3] = 255.toByte()
        }
        return WallpaperRaster(width, height, rgba)
    }

    private fun u(b: Byte) = b.toInt() and 0xFF

    @Test fun everyEffectKeepsTheRasterSize() {
        val raster = ramp()
        for (effect in WallpaperEffect.entries) assertEquals(effect.name, raster.rgba.size, raster.render(effect).size)
    }

    @Test fun scanlinesDarkenEveryThirdRowTo52Percent() {
        val raster = ramp()
        val out = raster.scanlines(light = false)
        val x = 40
        val w = raster.width
        val source = u(raster.rgba[x * 4])
        assertEquals((source * 0.52).toInt(), u(out[x * 4]))
        assertEquals(u(raster.rgba[(w + x) * 4]), u(out[(w + x) * 4]))
        assertEquals((source * 0.52).toInt(), u(out[(3 * w + x) * 4]))
    }

    @Test fun ditherDotsAreTwoByTwoAndEitherFullPeakOrEightPercent() {
        val raster = ramp()
        val out = raster.dither()
        val w = raster.width
        for (y in 0 until raster.height step 2) for (x in 0 until w step 2) {
            val i = (y * w + x) * 4
            // One color per 2×2 dot.
            assertTrue(out[i] == out[i + 4] && out[i] == out[i + w * 4])
            // Bright dots are scaled so the peak channel is 255.
            val peak = maxOf(u(out[i]), u(out[i + 1]), u(out[i + 2]))
            assertTrue(peak == 255 || peak <= (255 * 0.08 + 1).toInt())
        }
    }

    @Test fun halftoneOnBlackPaperKeepsSixtyPercentOfTheSource() {
        val black = WallpaperRaster(8, 8, ByteArray(8 * 8 * 4) { if (it % 4 == 3) 255.toByte() else 0 })
        assertTrue(black.halftone(light = false).withIndex().all { it.index % 4 == 3 || it.value.toInt() == 0 })
        // Light paper lifts the same source toward white.
        assertTrue(u(black.halftone(light = true)[0]) > 0)
    }

    @Test fun asciiCellsAreSixByEight() {
        val raster = ramp(60, 32)
        val out = raster.ascii(light = false)
        // Column 5 of every cell is spacing: never ink, so 60% of the source.
        for (y in 0 until raster.height) {
            val i = (y * raster.width + 5) * 4
            assertEquals((u(raster.rgba[i]) * 0.6).toInt(), u(out[i]))
        }
    }
}

class WallpaperFramingTests {
    @Test fun coverFillsTheBoundsAndTheFocalPointPicksTheCrop() {
        val centered = WallpaperFraming.fitted(2000.0, 1000.0, 400.0, 600.0, WallpaperAdjustment())!!
        assertEquals(600.0, centered.height, 0.0)
        assertEquals(1200.0, centered.width, 0.0)
        assertEquals(-400.0, centered.x, 0.0)
        assertEquals(0.0, WallpaperFraming.fitted(2000.0, 1000.0, 400.0, 600.0, WallpaperAdjustment(focalX = 0.0))!!.x, 0.0)
        assertEquals(1200.0, WallpaperFraming.fitted(2000.0, 1000.0, 400.0, 600.0, WallpaperAdjustment(zoom = 2.0))!!.height, 0.0)
    }

    @Test fun adjustmentsAreClamped() {
        assertEquals(WallpaperAdjustment(0.0, 0.5, 4.0), WallpaperAdjustment(-3.0, Double.NaN, 9.0).normalized)
    }

    @Test fun panningMovesTheFocalPointAgainstTheDrag() {
        // 800 px of horizontal overflow: dragging right by 80 moves 10% left.
        val next = WallpaperFraming.panned(WallpaperAdjustment(), 80.0, 0.0, 2000.0, 1000.0, 400.0, 600.0)
        assertTrue(abs(next.focalX - 0.4) < 0.0001)
        assertEquals(0.5, next.focalY, 0.0)
    }
}
