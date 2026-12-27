package net.byyourleave.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** #140: the pairing link, the redirect's session, and the dashboard's origin. */
class LinksTest {
    @Test
    fun the_session_is_taken_from_the_redirects_fragment() {
        assertEquals("0a1b2c", Links.session("http://100.64.0.7:8123/#session=0a1b2c"))
        assertEquals("0a1b2c", Links.session("http://desk.mesh.internal:8123/#session=0a1b2c"))
    }

    @Test
    fun anything_else_has_no_session() {
        assertNull(Links.session("http://100.64.0.7:8123/"))
        assertNull(Links.session("http://100.64.0.7:8123/#session="))
        assertNull(Links.session("http://100.64.0.7:8123/#session=XYZ"))
        assertNull(Links.session("http://100.64.0.7:8123/#session=0a1b&x=1"))
        assertNull(Links.session("http://100.64.0.7:8123/?session=0a1b"))
        assertNull(Links.session(null))
    }

    @Test
    fun a_typed_link_is_trimmed_and_must_be_http_with_a_host() {
        assertEquals("http://100.64.0.7:8123/pair?code=abc", Links.pairing("  http://100.64.0.7:8123/pair?code=abc \n").toString())
        assertEquals("https://desk.mesh.internal/pair?code=abc", Links.pairing("https://desk.mesh.internal/pair?code=abc").toString())
        assertNull(Links.pairing("ftp://100.64.0.7/pair"))
        assertNull(Links.pairing("javascript:alert(1)"))
        assertNull(Links.pairing("100.64.0.7:8123/pair"))
        assertNull(Links.pairing("http:///pair"))
        assertNull(Links.pairing(""))
        assertNull(Links.pairing("http://bad host/"))
    }

    @Test
    fun the_origin_is_scheme_host_and_port() {
        assertEquals("http://100.64.0.7:8123", Links.origin("http://100.64.0.7:8123/pair?code=abc"))
        assertEquals("http://desk.mesh.internal", Links.origin("http://Desk.Mesh.Internal/x"))
        assertNull(Links.origin("not a link"))
    }

    @Test
    fun only_the_dashboards_own_origin_stays_in_the_app() {
        val o = "http://100.64.0.7:8123"
        assertTrue(Links.sameOrigin("http://100.64.0.7:8123/", o))
        assertTrue(Links.sameOrigin("http://100.64.0.7:8123/api/me?x=1#f", o))
        assertFalse(Links.sameOrigin("http://100.64.0.7:8124/", o))
        assertFalse(Links.sameOrigin("https://100.64.0.7:8123/", o))
        assertFalse(Links.sameOrigin("http://example.org/", o))
        assertFalse(Links.sameOrigin("http://100.64.0.7:8123.example.org/", o))
        assertFalse(Links.sameOrigin(null, o))
    }
}
