package dev.cedar.cedar.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Fingerprint
import androidx.compose.material.icons.outlined.Lock
import androidx.compose.material.icons.outlined.LockOpen
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import dev.cedar.cedar.AppModel
import dev.cedar.cedar.R
import dev.cedar.cedar.storage.findActivity
import kotlinx.coroutines.launch

/** As the server asks (chat/README.md, "Lock and encryption"). */
private const val MIN_PASSWORD = 8

/**
 * Settings → Encryption: whether the server keeps its data encrypted and starts locked, unlocking
 * with this phone's fingerprint or face, locking now, and turning it on (the owner only; turning
 * it off and changing the password are in the browser).
 */
@Composable
fun EncryptionSection(app: AppModel) {
    LaunchedEffect(Unit) { app.refreshVault() }
    val activity = LocalContext.current.findActivity()
    val vault = app.vault
    // Read again whenever the server's answer changes (after enrolling or forgetting this phone).
    val enrolled = remember(vault) { app.unlocksWithBiometrics }
    var askingPassword by remember { mutableStateOf(false) }
    var turningOn by remember { mutableStateOf(false) }

    Section(stringResource(R.string.encryption))
    when {
        vault == null -> if (app.vaultError == null) Footnote(stringResource(R.string.encryption_loading))
        !vault.available -> Footnote(stringResource(R.string.encryption_unavailable))
        vault.enabled -> {
            StateRow(Icons.Outlined.Lock, stringResource(R.string.encryption_on), CedarColors.ok)
            Footnote(stringResource(R.string.encryption_on_footnote))
            if (app.deviceUnlock.available() || enrolled) {
                Row(
                    Modifier.fillMaxWidth().padding(vertical = 4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    SettingsIcon(Icons.Outlined.Fingerprint, MaterialTheme.colorScheme.primary)
                    Text(stringResource(R.string.encryption_biometrics), Modifier.weight(1f))
                    Switch(
                        checked = enrolled,
                        enabled = activity != null,
                        onCheckedChange = { on ->
                            if (on) askingPassword = true else activity?.let(app::forgetThisPhone)
                        },
                    )
                }
                Footnote(stringResource(R.string.encryption_biometrics_footnote))
            }
            if (vault.manage) {
                OutlinedButton(onClick = { app.lockNow() }) { Text(stringResource(R.string.encryption_lock_now)) }
            }
        }
        else -> {
            StateRow(Icons.Outlined.LockOpen, stringResource(R.string.encryption_off), CedarColors.secondaryText)
            Footnote(stringResource(R.string.encryption_off_footnote))
            if (vault.manage) {
                Button(onClick = { turningOn = true }) { Text(stringResource(R.string.encryption_turn_on)) }
            } else {
                Footnote(stringResource(R.string.encryption_not_yours))
            }
        }
    }
    app.vaultError?.let { Text(it, color = CedarColors.error, style = MaterialTheme.typography.bodySmall) }

    if (askingPassword && activity != null) {
        PasswordDialog(
            title = stringResource(R.string.encryption_biometrics),
            text = stringResource(R.string.encryption_enroll_text),
            onDismiss = { askingPassword = false },
        ) { password ->
            askingPassword = false
            app.enrollThisPhone(activity, password)
        }
    }
    if (turningOn) TurnOnDialog(app) { turningOn = false }
}

@Composable
private fun StateRow(icon: androidx.compose.ui.graphics.vector.ImageVector, text: String, tint: androidx.compose.ui.graphics.Color) {
    Row(Modifier.fillMaxWidth().padding(vertical = 4.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        SettingsIcon(icon, tint)
        Text(text, Modifier.weight(1f))
    }
}

/** Asks for the server's password, to enroll this phone. */
@Composable
private fun PasswordDialog(title: String, text: String, onDismiss: () -> Unit, onDone: (String) -> Unit) {
    var password by remember { mutableStateOf("") }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(title) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text(text)
                OutlinedTextField(
                    value = password,
                    onValueChange = { password = it },
                    label = { Text(stringResource(R.string.lock_password)) },
                    singleLine = true,
                    visualTransformation = PasswordVisualTransformation(),
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password, autoCorrectEnabled = false),
                    modifier = Modifier.fillMaxWidth(),
                )
            }
        },
        confirmButton = { TextButton(onClick = { onDone(password) }, enabled = password.isNotEmpty()) { Text(stringResource(R.string.lock_continue)) } },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.cancel)) } },
    )
}

/**
 * Turning encryption on: a password twice, then the recovery key, shown this once. The server
 * restarts locked meanwhile; the lock screen comes up once the key has been seen.
 */
@Composable
private fun TurnOnDialog(app: AppModel, onClose: () -> Unit) {
    val scope = rememberCoroutineScope()
    var password by remember { mutableStateOf("") }
    var again by remember { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    var recoveryKey by remember { mutableStateOf<String?>(null) }
    val clipboard = LocalClipboardManager.current

    val key = recoveryKey
    if (key != null) {
        AlertDialog(
            // The key is shown once: it is only closed on purpose.
            onDismissRequest = {},
            icon = { androidx.compose.material3.Icon(Icons.Outlined.Lock, null) },
            title = { Text(stringResource(R.string.encryption_recovery_title)) },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    Text(stringResource(R.string.encryption_recovery_text))
                    SelectionContainer {
                        Text(key, fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.titleMedium)
                    }
                    OutlinedButton(onClick = { clipboard.setText(AnnotatedString(key)) }) { Text(stringResource(R.string.encryption_recovery_copy)) }
                }
            },
            confirmButton = {
                TextButton(onClick = {
                    onClose()
                    app.encryptionShown()
                }) { Text(stringResource(R.string.encryption_recovery_saved)) }
            },
        )
        return
    }

    val short = password.isNotEmpty() && password.length < MIN_PASSWORD
    val mismatch = again.isNotEmpty() && again != password
    AlertDialog(
        onDismissRequest = { if (!busy) onClose() },
        title = { Text(stringResource(R.string.encryption_turn_on)) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text(stringResource(R.string.encryption_turn_on_text))
                OutlinedTextField(
                    value = password,
                    onValueChange = { password = it },
                    label = { Text(stringResource(R.string.encryption_new_password)) },
                    singleLine = true,
                    enabled = !busy,
                    isError = short,
                    supportingText = { if (short) Text(plural(R.plurals.encryption_password_short, MIN_PASSWORD, MIN_PASSWORD)) },
                    visualTransformation = PasswordVisualTransformation(),
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password, autoCorrectEnabled = false),
                    modifier = Modifier.fillMaxWidth(),
                )
                OutlinedTextField(
                    value = again,
                    onValueChange = { again = it },
                    label = { Text(stringResource(R.string.encryption_password_again)) },
                    singleLine = true,
                    enabled = !busy,
                    isError = mismatch,
                    supportingText = { if (mismatch) Text(stringResource(R.string.encryption_password_mismatch)) },
                    visualTransformation = PasswordVisualTransformation(),
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password, autoCorrectEnabled = false),
                    modifier = Modifier.fillMaxWidth(),
                )
                app.vaultError?.let { Text(it, color = CedarColors.error, style = MaterialTheme.typography.bodySmall) }
            }
        },
        confirmButton = {
            TextButton(
                enabled = !busy && password.length >= MIN_PASSWORD && password == again,
                onClick = {
                    busy = true
                    scope.launch {
                        recoveryKey = app.turnOnEncryption(password)
                        busy = false
                    }
                },
            ) { Text(stringResource(R.string.encryption_turn_on_confirm)) }
        },
        dismissButton = { TextButton(onClick = onClose, enabled = !busy) { Text(stringResource(R.string.cancel)) } },
    )
}
