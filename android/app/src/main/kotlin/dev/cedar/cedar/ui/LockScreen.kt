package dev.cedar.cedar.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Fingerprint
import androidx.compose.material.icons.outlined.Lock
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import dev.cedar.cedar.AppModel
import dev.cedar.cedar.R
import dev.cedar.cedar.storage.findActivity

/**
 * Over everything while the server is locked: its data is encrypted at rest and nobody has entered
 * the password since it started. The password opens it, or this phone's fingerprint or face once
 * it is enrolled (asked for at once when the screen comes up).
 */
@Composable
fun LockScreen(app: AppModel) {
    val activity = LocalContext.current.findActivity()
    // Not saveable: a password is not kept in the saved state.
    var password by remember { mutableStateOf("") }
    val biometrics = app.unlocksWithBiometrics && activity != null
    var asked by rememberSaveable { mutableStateOf(false) }
    LaunchedEffect(biometrics) {
        if (biometrics && !asked && activity != null) {
            asked = true
            app.unlockWithBiometrics(activity)
        }
    }
    val submit = { if (password.isNotEmpty()) app.unlock(password) }

    Box(Modifier.fillMaxSize().imePadding(), contentAlignment = Alignment.Center) {
        Column(
            Modifier.widthIn(max = 420.dp).fillMaxWidth().verticalScroll(rememberScrollState()).padding(24.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            Icon(Icons.Outlined.Lock, null, Modifier.size(48.dp), tint = MaterialTheme.colorScheme.primary)
            Text(stringResource(R.string.lock_title), style = MaterialTheme.typography.headlineSmall, textAlign = TextAlign.Center)
            Text(
                stringResource(R.string.lock_text),
                style = MaterialTheme.typography.bodyMedium,
                color = CedarColors.secondaryText,
                textAlign = TextAlign.Center,
            )
            OutlinedTextField(
                value = password,
                onValueChange = { password = it; app.unlockError = null },
                label = { Text(stringResource(R.string.lock_password)) },
                singleLine = true,
                enabled = !app.unlocking,
                visualTransformation = PasswordVisualTransformation(),
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password, autoCorrectEnabled = false, imeAction = ImeAction.Go),
                keyboardActions = KeyboardActions(onGo = { submit() }),
                modifier = Modifier.fillMaxWidth(),
            )
            app.unlockError?.let { Text(it, color = CedarColors.error, style = MaterialTheme.typography.bodySmall, textAlign = TextAlign.Center) }
            Button(onClick = submit, enabled = password.isNotEmpty() && !app.unlocking, modifier = Modifier.fillMaxWidth()) {
                if (app.unlocking) {
                    CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
                    Spacer(Modifier.width(8.dp))
                    Text(stringResource(R.string.lock_unlocking))
                } else {
                    Text(stringResource(R.string.lock_unlock))
                }
            }
            if (biometrics) {
                OutlinedButton(onClick = { activity?.let(app::unlockWithBiometrics) }, enabled = !app.unlocking, modifier = Modifier.fillMaxWidth()) {
                    Icon(Icons.Outlined.Fingerprint, null, Modifier.size(18.dp))
                    Spacer(Modifier.width(8.dp))
                    Text(stringResource(R.string.lock_unlock_biometrics))
                }
            }
            Spacer(Modifier.height(4.dp))
            Footnote(stringResource(R.string.lock_footnote))
            Row(horizontalArrangement = Arrangement.Center, modifier = Modifier.fillMaxWidth()) {
                TextButton(onClick = { app.showingSettings = true }) { Text(stringResource(R.string.lock_server_settings)) }
            }
        }
    }
}

/** After a password unlock, on a phone that could: use the fingerprint or face from now on? */
@Composable
fun BiometricOffer(app: AppModel) {
    if (app.biometricOffer == null) return
    val activity = LocalContext.current.findActivity()
    AlertDialog(
        onDismissRequest = { app.answerBiometricOffer(activity, accept = false) },
        icon = { Icon(Icons.Outlined.Fingerprint, null) },
        title = { Text(stringResource(R.string.lock_offer_title)) },
        text = { Text(stringResource(R.string.lock_offer_text)) },
        confirmButton = { TextButton(onClick = { app.answerBiometricOffer(activity, accept = true) }) { Text(stringResource(R.string.lock_offer_yes)) } },
        dismissButton = { TextButton(onClick = { app.answerBiometricOffer(activity, accept = false) }) { Text(stringResource(R.string.lock_not_now)) } },
    )
}
