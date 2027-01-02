package dev.cedar.core

import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import org.conscrypt.Conscrypt
import org.conscrypt.HpkeContextRecipient
import java.security.KeyPairGenerator
import java.util.Base64
import kotlin.test.AfterTest
import kotlin.test.BeforeTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNotEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue

/** Credentials: what the server lists, what the form sends, and that secrets leave sealed. */
class CredentialsTest {
    private lateinit var server: MockWebServer
    private lateinit var client: ChatClient

    private val provider = Conscrypt.newProvider()
    private val keys = KeyPairGenerator.getInstance("XWING", provider).generateKeyPair()

    /** The server's public key, without the X.509 wrapping: the last 1216 bytes of it. */
    private val publicKey: String = Base64.getEncoder().encodeToString(keys.public.encoded.takeLast(1216).toByteArray())
    private val key = SealingKey(Sealing.ALG, "k1", publicKey, "cedar-credentials:v1:seal")

    @BeforeTest
    fun start() {
        server = MockWebServer()
        server.start()
        client = ChatClient(server.url("/"), "tok")
    }

    @AfterTest
    fun stop() = server.shutdown()

    private fun json(body: String, code: Int = 200) =
        MockResponse().setResponseCode(code).setHeader("Content-Type", "application/json").setBody(body)

    private fun sealingKey() = json("""{"alg":"${Sealing.ALG}","key_id":"k1","public_key":"$publicKey","info":"cedar-credentials:v1:seal"}""")

    private fun open(sealed: kotlinx.serialization.json.JsonElement?, aad: String = "k1"): String {
        val recipient = HpkeContextRecipient.getInstance("XWING/HKDF_SHA256/AES_256_GCM", provider)
        recipient.init(Base64.getDecoder().decode(sealed["enc"].str), keys.private, "cedar-credentials:v1:seal".toByteArray())
        return recipient.open(Base64.getDecoder().decode(sealed["ciphertext"].str), aad.toByteArray()).decodeToString()
    }

    private val saved = CedarJson.decodeFromString(
        CredentialsList.serializer(),
        """{"supported":true,"available":true,"encrypted":false,"encryption_required":"Turn it on.","can_manage_server":false,
            "sealing":"${Sealing.ALG}",
            "kinds":[{"id":"api_key","needs_encryption":false,"uses":["request"],"approval":"first"},
                     {"id":"login","needs_encryption":true,"uses":["type"],"approval":"always"}],
            "credentials":[
              {"id":"c1","scope":"mine","kind":"login","name":"portal","label":"Portal","about":{"username":"kim","url":"https://x.test","notes":"n"},
               "policy":{"hosts":["x.test"],"uses":["type","env"],"approval":"always"},"fields":["password"],"created_at":1,"updated_at":2,"last_used_at":null,"expires_at":null},
              {"id":"c2","scope":"server","kind":"api_key","name":"brave","label":"","policy":{"hosts":["api.test"],"uses":["request"],"approval":"first","inject":"basic"},"fields":["value"],"created_at":1,"updated_at":2,"last_used_at":1700000000000,"expires_at":5}]}""",
    )

    @Test
    fun readsTheListAndWhatItAllows() {
        val (mine, servers) = saved.credentials
        assertEquals("Portal", mine.title)
        assertEquals("brave", servers.title)
        assertTrue(saved.mayChange(mine))
        assertFalse(saved.mayChange(servers))
        assertTrue(saved.locks("login"))
        assertFalse(saved.locks("api_key"))
        assertFalse(saved.copy(encrypted = true).locks("login"))
    }

    @Test
    fun anOlderServerHasNone() = runBlocking {
        server.enqueue(json("""{"error":{"code":"not_found","message":"no such route"}}""", 404))
        assertFalse(client.credentials().supported)
    }

    @Test
    fun sealsToTheServersKey() {
        assertTrue(Sealing.available())
        val secret = buildJsonObject { put("fields", buildJsonObject { put("value", "geheim-é") }) }
        val sealed = Sealing.seal(key, secret)
        assertEquals("k1", sealed["key_id"].str)
        assertEquals(1120, Base64.getDecoder().decode(sealed["enc"].str).size)
        assertEquals(secret.toString(), open(sealed))
        // Bound to the key's id, and different each time.
        assertFailsWith<Exception> { open(sealed, aad = "k2") }
        assertNotEquals(sealed, Sealing.seal(key, secret))
    }

    @Test
    fun refusesAKeyOrASchemeItDoesNotKnow() {
        val secret = JsonObject(mapOf("fields" to JsonPrimitive("x")))
        assertFailsWith<IllegalArgumentException> { Sealing.seal(key.copy(alg = "other"), secret) }
        assertFailsWith<IllegalArgumentException> { Sealing.seal(key.copy(publicKey = "AAAA"), secret) }
    }

    @Test
    fun aNewOneIsSentSealed() = runBlocking {
        server.enqueue(sealingKey())
        server.enqueue(json("""{"id":"c3"}""", 201))
        val draft = CredentialDraft.new(CredentialKind.API_KEY, saved).copy(label = "Brave Süche!", values = mapOf("value" to " s3cret "), hosts = "api.brave.test, b.test")
        assertNull(draft.problem())
        client.saveCredential(draft)
        assertEquals("/api/credentials/sealing-key", server.takeRequest().path)
        val request = server.takeRequest()
        assertEquals("POST", request.method)
        val text = request.body.readUtf8()
        assertFalse("s3cret" in text)
        val body = parseJson(text)
        assertNull(body["fields"])
        assertEquals("""{"fields":{"value":"s3cret"}}""", open(body["sealed"]))
        assertEquals("brave-su-che", body["name"].str)
        assertEquals("api_key", body["kind"].str)
        assertNull(body["scope"])
        assertEquals(
            parseJson("""{"hosts":["api.brave.test","b.test"],"uses":["request"],"approval":"first","inject":{"header":{"name":"Authorization","prefix":"Bearer "}}}"""),
            body["policy"],
        )
    }

    @Test
    fun aSecretThatCannotBeSealedIsNotSent() = runBlocking {
        server.enqueue(json("""{"alg":"something-newer","key_id":"k9","public_key":"AAAA","info":"x"}"""))
        val draft = CredentialDraft.new(CredentialKind.API_KEY, saved).copy(label = "Brave", values = mapOf("value" to "s3cret"), hosts = "b.test")
        assertFailsWith<ChatException.NotSealed> { client.saveCredential(draft) }
        assertEquals(1, server.requestCount)
    }

    @Test
    fun anEditKeepsWhatTheFormDoesNotShow() = runBlocking {
        server.enqueue(json("{}"))
        val draft = CredentialDraft.edit(saved.credentials[0])!!.copy(about = mapOf("username" to ""))
        client.saveCredential(draft)
        // No secret typed: none sent, and no key fetched for it.
        val request = server.takeRequest()
        assertEquals("PATCH", request.method)
        assertEquals("/api/credentials/c1", request.path)
        val body = parseJson(request.body.readUtf8())
        assertEquals(parseJson("""{"url":"https://x.test","notes":"n"}"""), body["about"])
        assertEquals(parseJson("""["type","env"]"""), body["policy"]["uses"])
        assertNull(body["sealed"])
        assertNull(body["name"])
        // Basic is not one of the form's two ways, so it is left alone.
        val basic = CredentialDraft.edit(saved.credentials[1])!!
        assertTrue(basic.keepsInject)
        assertNull(basic.body()["policy"]["inject"])
    }

    @Test
    fun saysWhatIsMissing() {
        val login = CredentialDraft.new(CredentialKind.LOGIN, saved)
        assertEquals(CredentialDraft.Problem.NoLabel, login.problem())
        assertEquals(CredentialDraft.Problem.Missing("password"), login.copy(label = "P").problem())
        assertEquals(CredentialDraft.Problem.NoHosts, login.copy(label = "P", values = mapOf("password" to "x")).problem())
        val bank = CredentialDraft(CredentialKind.BANK, label = "B")
        assertEquals(CredentialDraft.Problem.NoValue, bank.problem())
        // The draft never prints what was typed.
        assertFalse("x" in login.copy(values = mapOf("password" to "x")).toString().removePrefix("CredentialDraft"))
    }

    @Test
    fun revealsForAProof() = runBlocking {
        server.enqueue(json("""{"id":"c1","name":"portal","fields":{"password":"pw"}}"""))
        server.enqueue(json("""{"error":{"code":"wrong_credential","message":"wrong"}}""", 403))
        val shown = client.revealCredential("c1", CredentialProof.Device("d1", "s"))
        assertEquals(mapOf("password" to "pw"), shown.fields)
        assertFalse("pw" in shown.toString())
        val request = server.takeRequest()
        assertEquals("/api/credentials/c1/reveal", request.path)
        assertEquals(parseJson("""{"device_id":"d1","device_secret":"s"}"""), parseJson(request.body.readUtf8()))
        val wrong = assertFailsWith<ChatException.Api> { client.revealCredential("c1", CredentialProof.Password("x")) }
        assertTrue(wrong.isWrongCredential)
    }

    @Test
    fun tellsARecoveryKeyFromAPassword() {
        assertTrue(CredentialProof.looksLikeRecoveryKey(List(13) { "AB2z" }.joinToString("-")))
        assertFalse(CredentialProof.looksLikeRecoveryKey(List(13) { "AB1Z" }.joinToString("-")))
        assertFalse(CredentialProof.looksLikeRecoveryKey("correct horse battery staple"))
    }

    @Test
    fun readsTheLog() = runBlocking {
        server.enqueue(json("""{"entries":[
            {"seq":2,"at":20,"credential_id":"c1","credential":"portal","event":"refused","run_id":null,"detail":{"tool":"browser","why":"not its site"},"hash":"aa"},
            {"seq":1,"at":10,"credential_id":"c1","credential":"portal","event":"used","run_id":"r","detail":{"tool":"browser","host":"x.test"},"hash":"bb"}],"next_before":1}"""))
        val log = client.credentialLog(before = 3)
        assertEquals("/api/credentials/log?scope=mine&before=3", server.takeRequest().path)
        assertEquals(listOf("not its site", "browser → x.test"), log.entries.map { it.summary })
        assertEquals(1L, log.nextBefore)
    }
}
