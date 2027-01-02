package dev.cedar.cedar.ui

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.os.PersistableBundle
import androidx.activity.compose.BackHandler
import androidx.annotation.StringRes
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.outlined.Add
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material.icons.outlined.Delete
import androidx.compose.material.icons.outlined.Edit
import androidx.compose.material.icons.outlined.Key
import androidx.compose.material.icons.outlined.Visibility
import androidx.compose.material.icons.outlined.WarningAmber
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.SecureFlagPolicy
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import dev.cedar.cedar.AppModel
import dev.cedar.cedar.R
import dev.cedar.cedar.storage.findActivity
import dev.cedar.core.ChatException
import dev.cedar.core.Credential
import dev.cedar.core.CredentialDraft
import dev.cedar.core.CredentialEvent
import dev.cedar.core.CredentialKind
import dev.cedar.core.CredentialsList
import dev.cedar.core.Sealing
import dev.cedar.core.str
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.time.Instant

/** How long values read back stay on the screen. */
private const val REVEALED_FOR_MS = 60_000L

/**
 * Settings → Credentials: the API keys, logins, cards and bank details the person keeps for Cedar
 * to use, as the web chat's page lists them. What is typed here is sealed to the server's key
 * before it leaves the phone (core's `Sealing`). A tap edits one; a long press offers the rest.
 * Changes apply at once. Importing from a password manager is in the browser.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun CredentialsScreen(app: AppModel) {
    val scope = rememberCoroutineScope()
    var deleting by remember { mutableStateOf<Credential?>(null) }
    var revealing by remember { mutableStateOf<Credential?>(null) }
    var notice by remember { mutableStateOf<String?>(null) }
    var actionError by remember { mutableStateOf<String?>(null) }

    fun act(block: suspend () -> Unit) {
        scope.launch {
            try {
                block()
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                actionError = app.describe(e)
                app.refreshCredentials()
            }
        }
    }

    LaunchedEffect(Unit) { app.refreshCredentials() }

    val list = app.credentials
    val form = app.credentialForm
    if (form != null && list != null) {
        CredentialFormScreen(app, list, form)
        return
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(stringResource(R.string.cred_title)) },
                navigationIcon = {
                    IconButton(onClick = { app.showingCredentials = false }) {
                        Icon(Icons.AutoMirrored.Filled.ArrowBack, stringResource(R.string.back))
                    }
                },
                actions = {
                    if (list != null && list.available) {
                        IconButton(onClick = { app.credentialForm = CredentialDraft.new(CredentialKind.API_KEY, list) }) {
                            Icon(Icons.Outlined.Add, stringResource(R.string.cred_add))
                        }
                    }
                },
            )
        },
    ) { padding ->
        Box(Modifier.padding(padding).fillMaxSize(), contentAlignment = Alignment.TopCenter) {
            LazyColumn(Modifier.widthIn(max = 640.dp).fillMaxSize()) {
                app.credentialsError?.let { error -> item { ErrorLine(error) } }
                when {
                    list == null -> if (app.credentialsError == null) item { Loading() }
                    !list.supported -> item {
                        EmptyState(Icons.Outlined.Key, stringResource(R.string.cred_title), stringResource(R.string.cred_old_server), Modifier.padding(top = 80.dp))
                    }
                    !list.available -> item {
                        Notice(stringResource(R.string.cred_unavailable_title), stringResource(R.string.cred_unavailable)) { app.showingCredentials = false }
                    }
                    else -> {
                        item { Box(Modifier.padding(16.dp)) { Footnote(stringResource(R.string.cred_what)) } }
                        if (!list.encrypted) {
                            item {
                                Notice(stringResource(R.string.cred_encryption_title), stringResource(R.string.cred_encryption_why)) { app.showingCredentials = false }
                            }
                        }
                        if (list.credentials.isEmpty()) {
                            item { Box(Modifier.padding(16.dp)) { Text(stringResource(R.string.cred_empty)) } }
                        }
                        val (servers, mine) = list.credentials.partition { it.isServers }
                        val row: @Composable (Credential) -> Unit = { credential ->
                            CredentialRow(
                                list, credential,
                                onEdit = { CredentialDraft.edit(credential)?.let { app.credentialForm = it } },
                                onReveal = { revealing = credential },
                                onAskAgain = {
                                    act {
                                        app.askAgainForCredential(credential)
                                        notice = app.text().getString(R.string.cred_ask_again_done, credential.title)
                                    }
                                },
                                onDelete = { deleting = credential },
                            )
                        }
                        group(R.string.cred_group_mine, null, mine, row)
                        group(R.string.cred_group_server, if (list.canManageServer) R.string.cred_group_server_admin else R.string.cred_group_server_note, servers, row)
                        activity(app, list)
                        item { Box(Modifier.padding(16.dp)) { Footnote(stringResource(R.string.cred_import_web)) } }
                    }
                }
            }
        }
    }

    deleting?.let { credential ->
        AlertDialog(
            onDismissRequest = { deleting = null },
            text = { Text(stringResource(R.string.cred_delete_confirm, credential.title)) },
            confirmButton = {
                TextButton(onClick = {
                    deleting = null
                    act { app.deleteCredential(credential) }
                }) { Text(stringResource(R.string.delete), color = CedarColors.error) }
            },
            dismissButton = { TextButton(onClick = { deleting = null }) { Text(stringResource(R.string.cancel)) } },
        )
    }
    revealing?.let { RevealDialog(app, it) { revealing = null } }
    notice?.let { text ->
        AlertDialog(
            onDismissRequest = { notice = null },
            text = { Text(text) },
            confirmButton = { TextButton(onClick = { notice = null }) { Text(stringResource(R.string.ok)) } },
        )
    }
    ErrorDialog(stringResource(R.string.could_not_do_that), actionError) { actionError = null }
}

private fun LazyListScope.group(@StringRes title: Int, @StringRes note: Int?, credentials: List<Credential>, row: @Composable (Credential) -> Unit) {
    if (credentials.isEmpty()) return
    item {
        Column(Modifier.padding(horizontal = 16.dp, vertical = 8.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(stringResource(title), style = MaterialTheme.typography.labelMedium, color = CedarColors.secondaryText)
            note?.let { Footnote(stringResource(it)) }
        }
    }
    items(credentials, key = { it.id }) {
        row(it)
        HorizontalDivider()
    }
}

/** Why something can't be kept here yet, with the way back to Settings, where Encryption is. */
@Composable
private fun Notice(title: String, text: String, onOpen: () -> Unit) {
    Row(Modifier.fillMaxWidth().padding(16.dp), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        Icon(Icons.Outlined.WarningAmber, null, Modifier.size(20.dp), tint = CedarColors.secondaryText)
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(title, fontWeight = FontWeight.SemiBold)
            Footnote(text)
            QuietButton(onClick = onOpen) { Text(stringResource(R.string.cred_encryption_open)) }
        }
    }
}

@Composable
private fun CredentialRow(
    list: CredentialsList,
    credential: Credential,
    onEdit: () -> Unit,
    onReveal: () -> Unit,
    onAskAgain: () -> Unit,
    onDelete: () -> Unit,
) {
    val mayChange = list.mayChange(credential)
    // A kind this app doesn't know is listed, and can only be deleted.
    val known = CredentialKind.of(credential.kind) != null
    val menu = if (!mayChange) emptyList() else buildList {
        if (known) add(MenuAction(stringResource(R.string.edit), Icons.Outlined.Edit, run = onEdit))
        if (list.encrypted) add(MenuAction(stringResource(R.string.cred_reveal), Icons.Outlined.Visibility, run = onReveal))
        if (credential.policy.approval == "first") add(MenuAction(stringResource(R.string.cred_ask_again), Icons.Outlined.Key, run = onAskAgain))
        add(MenuAction(stringResource(R.string.delete), Icons.Outlined.Delete, destructive = true, run = onDelete))
    }
    MenuRow(selected = false, onClick = if (mayChange && known) onEdit else null, menu = menu) {
        Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 10.dp), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(credential.title, Modifier.weight(1f, fill = false), fontWeight = FontWeight.SemiBold)
                Text(named(kindLabel(credential.kind), credential.kind), style = MaterialTheme.typography.labelSmall, color = CedarColors.secondaryText)
                if (credential.expiresAt?.let { it < System.currentTimeMillis() } == true) {
                    Text(stringResource(R.string.cred_expired), style = MaterialTheme.typography.labelSmall, color = CedarColors.error)
                }
            }
            val about = credential.about.mapNotNull { (key, value) -> value.str?.let { "${named(aboutLabel(key), key)}: $it" } }
            val fields = credential.fields.map { named(fieldLabel(it), it) }.joinToString(", ")
            Detail((about + stringResource(R.string.cred_row_keeps, fields)).joinToString(" · "))
            Detail("${usedOn(credential)} · ${named(approvalShort(credential.policy.approval), credential.policy.approval)}")
            val used = credential.lastUsedAt?.let { stringResource(R.string.cred_row_last_used, relative(Instant.ofEpochMilli(it))) }
                ?: stringResource(R.string.cred_row_never_used)
            Detail("${stringResource(R.string.cred_row_name, credential.name)} · $used")
        }
    }
}

@Composable
private fun Detail(text: String) = Text(text, style = MaterialTheme.typography.bodySmall, color = CedarColors.secondaryText)

@Composable
private fun usedOn(credential: Credential): String {
    val policy = credential.policy
    val ways = policy.uses.map { named(useLabel(it), it) }.joinToString(", ")
    return when {
        policy.uses.isEmpty() -> stringResource(R.string.cred_row_not_used)
        policy.hosts.isEmpty() -> stringResource(R.string.cred_row_no_hosts)
        else -> stringResource(R.string.cred_row_used_on, ways, policy.hosts.joinToString(", "))
    }
}

// -- reading values back ------------------------------------------------------------------------

/**
 * The saved values, after the fingerprint or face that unlocks Cedar on this phone, or its
 * password. They are held by this dialog alone, which can't be captured, and go when it closes:
 * after a minute, when the app leaves the screen, or when Cedar is locked.
 */
@Composable
private fun RevealDialog(app: AppModel, credential: Credential, onClose: () -> Unit) {
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    val activity = context.findActivity()
    var password by remember { mutableStateOf("") }
    var values by remember { mutableStateOf<Map<String, String>?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }

    suspend fun attempt(read: suspend () -> Map<String, String>?) {
        busy = true
        error = null
        try {
            read()?.let { values = it }
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            error = if (e is ChatException && e.isWrongCredential) app.text().getString(R.string.cred_reveal_wrong) else app.describe(e)
        } finally {
            busy = false
        }
    }

    LaunchedEffect(Unit) {
        if (activity != null && app.unlocksWithBiometrics) attempt { app.revealCredential(credential, activity)?.fields }
    }
    LaunchedEffect(values != null) {
        if (values != null) {
            delay(REVEALED_FOR_MS)
            onClose()
        }
    }
    LaunchedEffect(app.locked) { if (app.locked) onClose() }
    LifecycleEventEffect(Lifecycle.Event.ON_STOP) { onClose() }

    val shown = values
    AlertDialog(
        onDismissRequest = onClose,
        properties = DialogProperties(securePolicy = SecureFlagPolicy.SecureOn),
        title = { Text(if (shown == null) stringResource(R.string.cred_reveal_title, credential.title) else credential.title) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                if (shown == null) {
                    Text(stringResource(R.string.cred_reveal_text))
                    OutlinedTextField(
                        value = password,
                        onValueChange = { password = it },
                        label = { Text(stringResource(R.string.cred_reveal_label)) },
                        singleLine = true,
                        enabled = !busy,
                        visualTransformation = PasswordVisualTransformation(),
                        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password, autoCorrectEnabled = false),
                        modifier = Modifier.fillMaxWidth(),
                    )
                    error?.let { Text(it, color = CedarColors.error, style = MaterialTheme.typography.bodySmall) }
                } else {
                    shown.forEach { (name, value) ->
                        val label = named(fieldLabel(name), name)
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            Column(Modifier.weight(1f)) {
                                Text(label, style = MaterialTheme.typography.labelMedium, color = CedarColors.secondaryText)
                                SelectionContainer { Text(value, fontFamily = FontFamily.Monospace) }
                            }
                            IconButton(onClick = { copySecret(context, label, value) }) {
                                Icon(Icons.Outlined.ContentCopy, "${stringResource(R.string.copy)}: $label")
                            }
                        }
                    }
                    Footnote(stringResource(R.string.cred_reveal_note))
                }
            }
        },
        confirmButton = {
            if (shown == null) {
                TextButton(
                    enabled = !busy && password.isNotEmpty(),
                    onClick = { scope.launch { attempt { app.revealCredential(credential, password).fields } } },
                ) { Text(stringResource(R.string.cred_reveal_go)) }
            } else {
                TextButton(onClick = onClose) { Text(stringResource(R.string.cred_reveal_hide)) }
            }
        },
        dismissButton = { if (shown == null) TextButton(onClick = onClose) { Text(stringResource(R.string.cancel)) } },
    )
}

/** Copies a secret, marked so that the keyboard and the system don't show it in their previews. */
private fun copySecret(context: Context, label: String, value: String) {
    val clip = ClipData.newPlainText(label, value)
    clip.description.extras = PersistableBundle().apply {
        // ClipDescription.EXTRA_IS_SENSITIVE, which has a name only from Android 13 on.
        putBoolean("android.content.extra.IS_SENSITIVE", true)
    }
    context.getSystemService(ClipboardManager::class.java)?.setPrimaryClip(clip)
}

// -- the form -----------------------------------------------------------------------------------

/** A new credential, or a change to one. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun CredentialFormScreen(app: AppModel, list: CredentialsList, draft: CredentialDraft) {
    val scope = rememberCoroutineScope()
    val current = draft.current
    val start = remember { draft }
    var saving by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    var discarding by remember { mutableStateOf(false) }
    val seals by produceState<Boolean?>(null) { value = withContext(Dispatchers.Default) { Sealing.available() } }

    fun edit(change: CredentialDraft) {
        app.credentialForm = change
        error = null
    }

    fun close() {
        if (saving) return
        if (draft != start && draft != CredentialDraft.new(draft.kind, list)) discarding = true else app.credentialForm = null
    }

    fun save() {
        draft.problem()?.let { problem ->
            error = app.text().run {
                when (problem) {
                    CredentialDraft.Problem.NoLabel -> getString(R.string.cred_form_no_label)
                    CredentialDraft.Problem.NoValue -> getString(R.string.cred_form_no_value)
                    CredentialDraft.Problem.NoHosts -> getString(R.string.cred_form_no_hosts)
                    is CredentialDraft.Problem.Missing -> getString(R.string.cred_form_missing, fieldLabel(problem.field)?.let(::getString) ?: problem.field)
                }
            }
            return
        }
        saving = true
        error = null
        scope.launch {
            try {
                app.saveCredential(draft)
                app.credentialForm = null
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                error = app.describe(e)
            } finally {
                saving = false
            }
        }
    }

    BackHandler { close() }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(if (current == null) stringResource(R.string.cred_form_new_title) else stringResource(R.string.cred_form_edit_title, current.title)) },
                navigationIcon = { IconButton(onClick = ::close) { Icon(Icons.Filled.Close, stringResource(R.string.cancel)) } },
                actions = {
                    if (saving) CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
                    TextButton(onClick = ::save, enabled = !saving) { Text(stringResource(R.string.save)) }
                },
            )
        },
    ) { padding ->
        Box(Modifier.padding(padding).fillMaxSize(), contentAlignment = Alignment.TopCenter) {
            Column(
                Modifier.widthIn(max = 640.dp).fillMaxWidth().verticalScroll(rememberScrollState()).imePadding().padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                error?.let { Text(it, color = CedarColors.error) }
                if (current == null) {
                    val kinds = CredentialKind.entries.filter { kind -> list.kinds.isEmpty() || list.kind(kind.id) != null }
                    Picker(
                        label = stringResource(R.string.cred_form_kind),
                        value = named(kindLabel(draft.kind.id), draft.kind.id),
                        options = kinds.map { kind ->
                            val label = named(kindLabel(kind.id), kind.id)
                            kind.id to if (list.locks(kind.id)) stringResource(R.string.cred_kind_locked, label) else label
                        },
                    ) { id ->
                        val kind = CredentialKind.of(id)
                        when {
                            kind == null || kind == draft.kind -> Unit
                            // Refused until encryption is on: the reason, rather than a form that can't be saved.
                            list.locks(id) -> error = app.text().getString(R.string.cred_encryption_why)
                            else -> edit(CredentialDraft.new(kind, list).copy(label = draft.label, hosts = draft.hosts, forServer = draft.forServer))
                        }
                    }
                    Footnote(stringResource(kindHelp(draft.kind)))
                }
                OutlinedTextField(
                    value = draft.label,
                    onValueChange = { edit(draft.copy(label = it)) },
                    label = { Text(stringResource(R.string.cred_form_label)) },
                    singleLine = true,
                    keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Sentences),
                    modifier = Modifier.fillMaxWidth(),
                )
                for (key in draft.kind.about) {
                    OutlinedTextField(
                        value = draft.about[key].orEmpty(),
                        onValueChange = { edit(draft.copy(about = draft.about + (key to it))) },
                        label = { Text(named(aboutLabel(key), key)) },
                        supportingText = { Text(stringResource(R.string.cred_form_about_help)) },
                        singleLine = true,
                        keyboardOptions = KeyboardOptions(autoCorrectEnabled = false),
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
                for (field in draft.kind.fields) {
                    val saved = current?.fields?.contains(field.name) == true
                    val help = when {
                        saved -> stringResource(R.string.cred_form_kept)
                        field.name == "totp" -> stringResource(R.string.cred_field_totp_help)
                        !field.required -> stringResource(R.string.optional)
                        else -> null
                    }
                    OutlinedTextField(
                        value = draft.values[field.name].orEmpty(),
                        onValueChange = { edit(draft.copy(values = draft.values + (field.name to it))) },
                        label = { Text(named(fieldLabel(field.name), field.name)) },
                        supportingText = help?.let { { Text(it) } },
                        singleLine = !field.long,
                        minLines = if (field.long) 3 else 1,
                        visualTransformation = if (field.long) VisualTransformation.None else PasswordVisualTransformation(),
                        // The password keyboard learns nothing from what is typed.
                        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password, autoCorrectEnabled = false),
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
                OutlinedTextField(
                    value = draft.hosts,
                    onValueChange = { edit(draft.copy(hosts = it)) },
                    label = { Text(stringResource(R.string.cred_form_hosts)) },
                    placeholder = { Text(if (draft.kind == CredentialKind.API_KEY) "api.example.com" else "example.com") },
                    supportingText = { Text(stringResource(R.string.cred_form_hosts_help)) },
                    singleLine = true,
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri, autoCorrectEnabled = false),
                    modifier = Modifier.fillMaxWidth(),
                )

                HorizontalDivider()
                Section(stringResource(R.string.cred_form_uses))
                Check(stringResource(R.string.cred_use_type_label), stringResource(R.string.cred_use_type_help), "type" in draft.uses) { on ->
                    edit(draft.copy(uses = if (on) draft.uses + "type" else draft.uses - "type"))
                }
                Check(stringResource(R.string.cred_use_request_label), stringResource(R.string.cred_use_request_help), "request" in draft.uses) { on ->
                    edit(draft.copy(uses = if (on) draft.uses + "request" else draft.uses - "request"))
                }
                val approvals = listOf("always" to R.string.cred_approval_always, "first" to R.string.cred_approval_first, "never" to R.string.cred_approval_never)
                    .map { (id, label) -> id to stringResource(label) }
                Picker(stringResource(R.string.cred_form_approval), approvals.firstOrNull { it.first == draft.approval }?.second ?: draft.approval, approvals) {
                    edit(draft.copy(approval = it))
                }
                Footnote(stringResource(R.string.cred_form_approval_help))

                if (draft.kind == CredentialKind.API_KEY && !draft.keepsInject && "request" in draft.uses) {
                    HorizontalDivider()
                    Section(stringResource(R.string.cred_form_inject))
                    val ways = listOf("header" to stringResource(R.string.cred_form_inject_header), "query" to stringResource(R.string.cred_form_inject_query))
                    Picker(stringResource(R.string.cred_form_inject_how), ways[if (draft.injectQuery) 1 else 0].second, ways) { edit(draft.copy(injectQuery = it == "query")) }
                    OutlinedTextField(
                        value = draft.injectName,
                        onValueChange = { edit(draft.copy(injectName = it)) },
                        label = { Text(stringResource(R.string.cred_form_inject_name)) },
                        singleLine = true,
                        keyboardOptions = KeyboardOptions(autoCorrectEnabled = false),
                        modifier = Modifier.fillMaxWidth(),
                    )
                    if (!draft.injectQuery) {
                        OutlinedTextField(
                            value = draft.injectPrefix,
                            onValueChange = { edit(draft.copy(injectPrefix = it)) },
                            label = { Text(stringResource(R.string.cred_form_inject_prefix)) },
                            supportingText = { Text(stringResource(R.string.cred_form_inject_prefix_help)) },
                            singleLine = true,
                            keyboardOptions = KeyboardOptions(autoCorrectEnabled = false),
                            modifier = Modifier.fillMaxWidth(),
                        )
                    }
                }
                if (current == null && list.canManageServer) {
                    HorizontalDivider()
                    Check(stringResource(R.string.cred_form_server), stringResource(R.string.cred_form_server_help), draft.forServer) { edit(draft.copy(forServer = it)) }
                }
                seals?.let { Footnote(stringResource(if (it) R.string.cred_sealed else R.string.cred_not_sealed)) }
            }
        }
    }

    if (discarding) {
        AlertDialog(
            onDismissRequest = { discarding = false },
            title = { Text(stringResource(R.string.discard_changes_title)) },
            text = { Text(stringResource(R.string.cred_discard)) },
            confirmButton = { TextButton(onClick = { app.credentialForm = null }) { Text(stringResource(R.string.discard_changes), color = CedarColors.error) } },
            dismissButton = { TextButton(onClick = { discarding = false }) { Text(stringResource(R.string.keep_editing)) } },
        )
    }
}

@Composable
private fun Check(title: String, help: String, checked: Boolean, onChange: (Boolean) -> Unit) {
    Row(
        Modifier.fillMaxWidth().toggleable(checked, role = Role.Checkbox, onValueChange = onChange).padding(vertical = 4.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Checkbox(checked = checked, onCheckedChange = null)
        Column {
            Text(title)
            Footnote(help)
        }
    }
}

// -- activity -----------------------------------------------------------------------------------

/** The log's rows, as far as loaded, and whose log it is. */
private class Activity {
    var server by mutableStateOf(false)
    var entries by mutableStateOf<List<CredentialEvent>>(emptyList())
    var nextBefore by mutableStateOf<Long?>(null)
    var loaded by mutableStateOf(false)
    var error by mutableStateOf<String?>(null)

    suspend fun load(app: AppModel, more: Boolean) {
        try {
            val log = app.loadCredentialLog(server, if (more) nextBefore else null)
            entries = if (more) entries + log.entries else log.entries
            nextBefore = log.nextBefore.takeIf { log.entries.size >= PAGE }
            loaded = true
            error = null
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            error = app.describe(e)
        }
    }

    private companion object {
        /** A page of the log, as the chat server asks cedar for it. */
        const val PAGE = 50
    }
}

private fun LazyListScope.activity(app: AppModel, list: CredentialsList) {
    item {
        val scope = rememberCoroutineScope()
        val activity = remember { Activity() }
        // Again after a change here, which the log notes.
        LaunchedEffect(activity.server, list) { activity.load(app, more = false) }
        Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Section(stringResource(R.string.cred_activity_title))
            Footnote(stringResource(R.string.cred_activity_what))
            if (list.canManageServer) {
                Row(horizontalArrangement = Arrangement.spacedBy(16.dp)) {
                    for ((server, label) in listOf(false to R.string.cred_log_mine, true to R.string.cred_log_server)) {
                        Text(
                            stringResource(label),
                            Modifier.clickable { activity.server = server }.padding(vertical = 8.dp),
                            fontWeight = if (activity.server == server) FontWeight.SemiBold else null,
                            color = if (activity.server == server) MaterialTheme.colorScheme.primary else CedarColors.secondaryText,
                        )
                    }
                }
            }
            activity.error?.let { Text(it, color = CedarColors.error, style = MaterialTheme.typography.bodySmall) }
            if (activity.loaded && activity.entries.isEmpty()) Footnote(stringResource(R.string.cred_activity_empty))
            for (event in activity.entries) {
                Column {
                    Text(
                        "${named(eventLabel(event.event), event.event)} · ${event.credential}",
                        style = MaterialTheme.typography.bodyMedium,
                        color = if (event.event == "refused") CedarColors.error else MaterialTheme.colorScheme.onSurface,
                    )
                    Detail(listOf(shortDateTime(Instant.ofEpochMilli(event.at)), event.summary).filter { it.isNotEmpty() }.joinToString(" · "))
                }
            }
            if (activity.nextBefore != null) {
                QuietButton(onClick = { scope.launch { activity.load(app, more = true) } }) { Text(stringResource(R.string.cred_activity_more)) }
            }
        }
    }
}

// -- the server's words in the person's language -------------------------------------------------

/** The label, or the server's own word for what this app doesn't know. */
@Composable
private fun named(@StringRes label: Int?, raw: String): String = label?.let { stringResource(it) } ?: raw

private fun kindLabel(id: String): Int? = when (id) {
    "api_key" -> R.string.cred_kind_api_key
    "login" -> R.string.cred_kind_login
    "card" -> R.string.cred_kind_card
    "bank" -> R.string.cred_kind_bank
    "note" -> R.string.cred_kind_note
    else -> null
}

private fun kindHelp(kind: CredentialKind): Int = when (kind) {
    CredentialKind.API_KEY -> R.string.cred_kind_api_key_help
    CredentialKind.LOGIN -> R.string.cred_kind_login_help
    CredentialKind.CARD -> R.string.cred_kind_card_help
    CredentialKind.BANK -> R.string.cred_kind_bank_help
    CredentialKind.NOTE -> R.string.cred_kind_note_help
}

private fun aboutLabel(key: String): Int? = when (key) {
    "username" -> R.string.cred_about_username
    "holder" -> R.string.cred_about_holder
    "bank" -> R.string.cred_about_bank
    "url" -> R.string.cred_about_url
    "notes" -> R.string.cred_about_notes
    else -> null
}

private fun fieldLabel(name: String): Int? = when (name) {
    "value" -> R.string.cred_field_value
    "password" -> R.string.cred_field_password
    "totp" -> R.string.cred_field_totp
    "number" -> R.string.cred_field_number
    "expiry" -> R.string.cred_field_expiry
    "cvc" -> R.string.cred_field_cvc
    "iban" -> R.string.cred_field_iban
    "account" -> R.string.cred_field_account
    "pin" -> R.string.cred_field_pin
    else -> null
}

private fun useLabel(use: String): Int? = when (use) {
    "type" -> R.string.cred_use_type
    "request" -> R.string.cred_use_request
    "env" -> R.string.cred_use_env
    else -> null
}

private fun approvalShort(approval: String): Int? = when (approval) {
    "always" -> R.string.cred_approval_always_short
    "first" -> R.string.cred_approval_first_short
    "never" -> R.string.cred_approval_never_short
    else -> null
}

private fun eventLabel(event: String): Int? = when (event) {
    "created" -> R.string.cred_event_created
    "updated" -> R.string.cred_event_updated
    "deleted" -> R.string.cred_event_deleted
    "revealed" -> R.string.cred_event_revealed
    "used" -> R.string.cred_event_used
    "refused" -> R.string.cred_event_refused
    "imported" -> R.string.cred_event_imported
    "revoked" -> R.string.cred_event_revoked
    else -> null
}
