package com.localpocket.core

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull

class ModelsTest {
    @Test
    fun kindFilterMatchesLikeTheApps() {
        // Case: every KindFilter against every FavoriteKind.
        // Expected: TEXT = text + code, LINKS = link, IMAGES = image, FILES = file + video, ALL = all.
        val m = KindFilter.entries.associateWith { f -> FavoriteKind.entries.filter { f.matches(it) } }
        assertEquals(FavoriteKind.entries, m[KindFilter.ALL])
        assertEquals(listOf(FavoriteKind.TEXT, FavoriteKind.CODE), m[KindFilter.TEXT])
        assertEquals(listOf(FavoriteKind.LINK), m[KindFilter.LINKS])
        assertEquals(listOf(FavoriteKind.IMAGE), m[KindFilter.IMAGES])
        assertEquals(listOf(FavoriteKind.VIDEO, FavoriteKind.FILE), m[KindFilter.FILES])
        assertEquals(listOf(FavoriteKind.TEXT, FavoriteKind.LINK, FavoriteKind.CODE), FavoriteKind.entries.filter { it.isTextual })
    }

    @Test
    fun inviteLinkRoundTrips() {
        // Case: an "Add my device" invite on port 47600 shown for host 192.168.1.20, parsed back.
        // Expected: the link is faveshare://join?h=192.168.1.20&p=47600&c=K7Q2M9XD&k=mine and
        // parses to the same host, port, code and myDevice = true; no port gives no link.
        val i = Invite("K7Q2M9XD", true, 0, 47600)
        val url = i.url("192.168.1.20")
        assertEquals("faveshare://join?h=192.168.1.20&p=47600&c=K7Q2M9XD&k=mine", url)
        assertEquals(ScannedInvite("192.168.1.20", 47600, "K7Q2M9XD", true), ScannedInvite.parse(url!!))
        assertNull(Invite("K7Q2M9XD", false, 0, null).url("h"))
    }

    @Test
    fun scannedInviteRejectsBadLinks() {
        // Case: wrong scheme, missing host, port 0, port 70000, a 7-character code, a family invite
        // with an encoded host.
        // Expected: null for the five bad ones; the last parses with host "fe80::1%en0" and myDevice false.
        assertNull(ScannedInvite.parse("https://join?h=a&p=1&c=12345678"))
        assertNull(ScannedInvite.parse("faveshare://join?p=1&c=12345678"))
        assertNull(ScannedInvite.parse("faveshare://join?h=a&p=0&c=12345678"))
        assertNull(ScannedInvite.parse("faveshare://join?h=a&p=70000&c=12345678"))
        assertNull(ScannedInvite.parse("faveshare://join?h=a&p=1&c=1234567"))
        assertEquals(
            ScannedInvite("fe80::1%en0", 9, "ABCDEFGH", false),
            ScannedInvite.parse("faveshare://join?h=fe80%3A%3A1%25en0&p=9&c=ABCDEFGH&k=family"),
        )
    }

    @Test
    fun peopleGroupsMembersMeFirst() {
        // Case: members of three people (me = "p1" listed last, "p3" before "p2").
        // Expected: people in the order p1 (me, named from my person name), p2, p3; each with
        // its devices in member order.
        fun d(id: String, person: String?, name: String? = null) =
            DeviceInfo(id, id, DeviceKind.ANDROID, id == "a", true, "", null, personId = person, personName = name)
        val g = GroupState(
            hasGroup = true, members = listOf(d("c", "p3", "Cy"), d("b", "p2", "Bo"), d("b2", "p2"), d("a", "p1")),
            passwordChangeRecommended = false, removedFromGroup = false, myPersonId = "p1", myPersonName = "Ann",
        )
        val p = g.people
        assertEquals(listOf("p1", "p2", "p3"), p.map { it.id })
        assertEquals(listOf("Ann", "Bo", "Cy"), p.map { it.name })
        assertEquals(listOf(true, false, false), p.map { it.isMe })
        assertEquals(listOf("b", "b2"), p[1].devices.map { it.id })
    }

    @Test
    fun coreTextFormatsApplePlaceholders() {
        // Case: Apple format strings with %@, %lld, %d, positional %2$@ %1$@ and %%.
        // Expected: arguments substituted in order or by position, %% becomes %.
        assertEquals("Free up 5 MB now", CoreText.format("Free up %@ now", "5 MB"))
        assertEquals("3 tries, 4 left", CoreText.format("%lld tries, %d left", 3, 4))
        assertEquals("b then a", CoreText.format("%2\$@ then %1\$@", "a", "b"))
        assertEquals("Downloading… 40%", CoreText.format("Downloading… %lld%%", 40))
    }

    @Test
    fun coreTextWordsCodesAndBytes() {
        // Case: delivery and member codes, kind words and byte sizes with the default English.
        // Expected: the Apple wording ("Up to date", "Nearby · sending 3 changes", …) and
        // decimal byte units like Apple's ByteCountFormatter (.file).
        assertEquals("Up to date", CoreText.delivery(DeliveryCode.UP_TO_DATE))
        assertEquals("Downloading… 25%", CoreText.delivery(DeliveryCode.DOWNLOADING, 25))
        assertEquals("", CoreText.delivery(DeliveryCode.OTHER))
        assertEquals("Nearby · sending 3 changes", CoreText.member(MemberStatusCode.SENDING, true, 3))
        assertEquals("Nearby · sending…", CoreText.member(MemberStatusCode.SENDING, true, 0))
        assertEquals("Not nearby", CoreText.member(MemberStatusCode.CONNECTED, false))
        assertEquals("This device", CoreText.member(MemberStatusCode.THIS_DEVICE, true))
        assertEquals("Video", CoreText.kindWord(FavoriteKind.VIDEO))
        assertEquals("Temporary copy · 2 KB · cleared after 7 days", CoreText.storedCachedCopy(CoreText.bytes(2000)))
        assertEquals(listOf("1 byte", "999 bytes", "5 KB", "1.5 MB", "12 MB", "2 GB"),
            listOf(1L, 999L, 5000L, 1_500_000L, 12_000_000L, 2_000_000_000L).map(CoreText::defaultBytes))
    }

    @Test
    fun coreTextUsesTheInstalledTranslator() {
        // Case: install a translator that maps "Up to date" to German, then restore English.
        // Expected: the German line while installed; English again afterwards.
        val old = CoreText.translator
        try {
            CoreText.translator = { if (it == "Up to date") "Aktuell" else it }
            assertEquals("Aktuell", CoreText.delivery(DeliveryCode.UP_TO_DATE))
        } finally {
            CoreText.translator = old
        }
        assertEquals("Up to date", CoreText.delivery(DeliveryCode.UP_TO_DATE))
    }

    @Test
    fun coreErrorsHaveTheAppleMessages() {
        // Case: each CoreError with arguments.
        // Expected: the Apple wording with the numbers filled in; equal errors compare equal.
        assertEquals("That password didn't work. 2 tries left before a short wait.", CoreError.WrongPassword(2).message)
        assertEquals("That password didn't work.", CoreError.WrongPassword(null).message)
        assertEquals("Too many tries. Wait 5 minutes, then try again.", CoreError.TooManyAttempts(300).message)
        assertEquals("Too many tries. Wait 1 minutes, then try again.", CoreError.TooManyAttempts(10).message)
        assertEquals("Not enough free space. Free up 3 MB and try again.", CoreError.NoSpace(3_000_000).message)
        assertEquals(CoreError.NotFound(), CoreError.NotFound())
        assertEquals(CoreError.Invalid("x"), CoreError.Invalid("x"))
    }
}
