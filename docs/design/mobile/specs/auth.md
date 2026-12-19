# Auth and onboarding (screens 01-08)

Status: proposal, not implemented. Wireframes: [index](../index.html#g-auth). Decisions and conventions: [README](../README.md).

Paths in this file are relative to the repository root. `UI` means `rust/leptos_ui/src/components`. Copy in quotes is the desktop wording unless it says *proposed copy*.

Common to every screen in this flow:

- No tab bar. The app bar has a back button only where the flow allows going back.
- The primary button is pinned to the bottom safe area and rides above the keyboard (`visualViewport` resize; `env(safe-area-inset-bottom)`).
- Errors use `ErrorAlert` (`rust/shared_ui/src/display.rs:75`) under the heading; load failures use `LoadError` (`rust/shared_ui/src/display.rs:102`) with Retry.
- Offline: the request fails with a network error; the form keeps its values and shows the error. Nothing is cached for offline sign-in.
- Locked: these screens are the lock boundary. Backgrounding the app on 05 or 06 clears the password field.

<a id="s01"></a>
## 01. Welcome / login (v1)

[Wireframe](../screens/01-welcome-login.html)

- **Purpose:** sign in, or create an account.
- **Entry:** first launch; after sign-out; "Sign in with a different account" on 05.
- **Exits:** 02 (unverified email), 04 (pending policies), 05/09 via unlock or first setup, 03.
- **Layout:**
  1. Heading and subtitle from desktop `LoginForm` (`UI/auth/login_form.rs:11`).
  2. Email (`type=email`, `autocomplete=username`) and password (`autocomplete=current-password`) with Show toggle (`PasswordInput`, `rust/shared_ui/src/forms.rs:42`).
  3. "Forgot your password?" link to 03.
  4. Security promise: "Your data is encrypted before it leaves this device. The server never sees your plaintext." Must stay above the fold on a 667 pt tall phone.
  5. "Log In" pinned bottom; "Don't have an account? Sign Up" under it switches the same screen to sign-up (`SignupForm`, `UI/auth/signup_form.rs:23`).
- **Commands and types:** `login` (`rust/tauri/src/commands.rs:176`) with `LoginRequest` (`rust/api_types/src/auth.rs:8`); `signup_and_login` (`rust/tauri/src/commands.rs:137`) with `SignupAndLoginRequest` (`rust/tauri/src/models.rs:113`).
- **States and copy:** in progress (button label "Logging in..." and disabled), wrong password (server message in `ErrorAlert`), offline (network error text), sign-up variant (name, email, password, confirm).
- **Touch and platform:** 44 pt fields and buttons; password manager autofill allowed on both platforms; return key on email moves to password, on password submits. No haptics.
- **Reuse:** `LoginForm` and `SignupForm` logic as is; mobile layout only. Auth page switcher `UI/auth/auth_page.rs`.

<a id="s02"></a>
## 02. Verify email (v1)

[Wireframe](../screens/02-verify-email.html)

- **Purpose:** confirm the email address with the 6-digit code.
- **Entry:** after sign-up; when login reports an unverified email.
- **Exits:** automatic login, then 04/05/09; back to 01.
- **Layout:**
  1. "Verify Your Email" and the address.
  2. One code field, `inputmode=numeric`, `autocomplete=one-time-code`.
  3. "Resend Code" ("Sending..." while busy), 44 pt tall.
  4. "Verify Email" ("Verifying...") pinned above the keyboard.
- **Commands and types:** `verify_email` (`rust/tauri/src/commands.rs:195`) with `VerifyEmailRequest` (`rust/api_types/src/email_verification.rs:5`); `resend_verification` (`rust/tauri/src/commands.rs:207`).
- **States and copy:** wrong code (server message), resending, offline (network error).
- **Touch and platform:** iOS can offer the code from Mail only if the mail app supports it; do not promise it. Paste of a 6-digit code fills the field.
- **Reuse:** `EmailVerification` (`UI/auth/email_verification.rs:64`).

<a id="s03"></a>
## 03. Forgot password (v1)

[Wireframe](../screens/03-forgot-password.html)

- **Purpose:** request a reset link for the **account** password.
- **Entry:** 01. **Exits:** back to 01.
- **Layout:**
  1. "Forgot Password" and intro.
  2. Scope note: resets the account password only; it does not change the encryption password or unlock files.
  3. "Send Reset Link" pinned; "Back to Sign In" under it.
- **Commands and types:** no Tauri command. `ForgotPasswordForm` (`UI/auth/forgot_password_form.rs:79`) POSTs to `{API_BASE_URL}/password-reset/request` with `fetch` (`UI/auth/forgot_password_form.rs:21-46`); `API_BASE_URL` comes from `option_env!` at build time and defaults to localhost.
- **States and copy:** sent (generic confirmation, does not reveal whether the account exists), error/offline.
- **Touch and platform:** the reset completes in the system browser from the email link; nothing returns to the app.
- **Reuse:** form as is. Gap: mobile builds must set `API_BASE_URL` and the server must allow the app's WebView origin (open questions 18).

<a id="s04"></a>
## 04. Policy acceptance (v1)

[Wireframe](../screens/04-policy-acceptance.html)

- **Purpose:** accept pending Terms or Privacy Policy versions.
- **Entry:** after login when policies are pending. **Exits:** 05/09; 01 on sign out.
- **Layout:**
  1. "Before you continue" (update variant: "Our policies have been updated. Please review and accept them to continue using CloudLess.", `UI/auth/policy_acceptance.rs:197-203`).
  2. One card per policy with version and "View full policy" (opens the system browser).
  3. "Accept" primary; "Skip for now ({n} left)" only when allowed; "Sign out".
- **Commands and types:** `get_pending_policies` (`rust/tauri/src/commands.rs:3223`) returning `PendingPolicyResponse` (`rust/api_types/src/policy.rs:155`); `accept_policy` (`rust/tauri/src/commands.rs:3231`); `skip_policy` (`rust/tauri/src/commands.rs:3240`).
- **States and copy:** loading skeleton; load error with Retry (never an empty list).
- **Touch and platform:** cards scroll; the action stack stays pinned. No swipe-to-dismiss.
- **Reuse:** `PolicyAcceptance` (`UI/auth/policy_acceptance.rs:73`).

<a id="s05"></a>
## 05. Unlock (v1)

[Wireframe](../screens/05-unlock.html)

- **Purpose:** derive the key from the encryption password (or biometrics) and decide which device this phone is.
- **Entry:** every launch with a saved session; after Lock (33). **Exits:** Home (13); 08; 12b; restore-only Home; 06; 01.
- **Layout:**
  1. "Unlock Encryption" and prompt.
  2. Password with Show; return submits.
  3. "Forgot password? Use Recovery Key" to 06.
  4. "Unlock with Biometrics" ("Authenticating...") above "Unlock" when biometrics are available and enabled. Proposed: prompt once automatically per launch.
  5. "Sign in with a different account".
- **Commands and types:** `unlock_encryption` (`rust/tauri/src/commands.rs:255`) with `UnlockEncryptionRequest` (`rust/tauri/src/models.rs:131`); `biometric_unlock` (`rust/tauri/src/commands.rs:3568`); `is_biometric_available` (`rust/tauri/src/commands.rs:3494`); `is_biometric_enabled` (`rust/tauri/src/commands.rs:3513`); then `resolve_mobile_device` (`rust/tauri/src/commands.rs:914`) returning `DeviceResolutionResult` (`rust/tauri/src/models.rs:286`). `UnlockForm` already branches on platform (`UI/auth/unlock_form.rs:59`, `:305`).
- **Rule:** unlock never registers a device. `Resolved` goes to Home, `MultipleFound`/`NoneFound` go to 08, limit to 12b. Today `resolve_mobile_device` adopts a single same-platform match without asking (`rust/tauri/src/commands.rs:966-982`); the design shows 08 instead (open questions 3).
- **States and copy:** wrong password; "backups didn't load" (unlock worked, device lookup failed: error with Retry, no device created); resolving device (spinner, "Checking this device...", *proposed copy*).
- **Touch and platform:** Face ID needs `NSFaceIDUsageDescription`; Android uses BiometricPrompt with device credential fallback off (the password is the fallback). Light haptic on failure (proposed).
- **Reuse:** `UnlockForm` (`UI/auth/unlock_form.rs:236`).

<a id="s06"></a>
## 06. Unlock with recovery key (v1)

[Wireframe](../screens/06-recovery-key-unlock.html)

- **Purpose:** unlock when the encryption password is forgotten, then set a new one.
- **Entry:** 05. **Exits:** device resolution as in 05; back to 05 before submitting.
- **Layout:**
  1. "Recovery Key" and prompt.
  2. Key field: monospace, `autocapitalize=characters`, `autocorrect=off`, `spellcheck=false`; paste allowed.
  3. "Recover" pinned; "Back to password unlock".
  4. New-password step, no back button (desktop forces it).
- **Commands and types:** `unlock_with_recovery_key` (`rust/tauri/src/commands.rs:3365`) with `UnlockWithRecoveryKeyRequest` (`rust/tauri/src/models.rs:236`); `change_password_after_recovery` (`rust/tauri/src/commands.rs:3387`).
- **States and copy:** wrong key; passwords differ ("Passwords do not match."); minimum 12 characters as in 09.
- **Touch and platform:** keyboard type ASCII; the field never goes to the clipboard history.
- **Reuse:** recovery branch of `UnlockForm` (`UI/auth/unlock_form.rs:576`).

<a id="s07"></a>
## 07. Enable biometric prompt (v1, merged into a Home sheet)

[Wireframe](../screens/07-enable-biometric.html)

- **Purpose:** offer Face ID / fingerprint unlock once.
- **Entry:** first Home after a password unlock when biometrics are available but not enabled. **Exits:** Home.
- **Layout:** 1. Bottom sheet over Home: "Unlock with Face ID?" (*proposed copy*), short explanation that the password still works, "Turn on Face ID", "Not now".
- **Commands and types:** `is_biometric_available` (`rust/tauri/src/commands.rs:3494`), `is_biometric_enabled` (`rust/tauri/src/commands.rs:3513`), `enable_biometric_unlock` (`rust/tauri/src/commands.rs:3538`). Desktop offers this only in Settings (`UI/main_layout/settings_view.rs:3838`), which stays as 32.
- **States and copy:** enabling (spinner), error "Failed to enable: {msg}" (desktop wording).
- **Touch and platform:** sheet has a grab handle; swipe down equals "Not now". The "don't ask again" flag lives in WebView local storage per account (no command needed).
- **Merge note:** listed in the README: 07 is a sheet, not a full screen.

<a id="s08"></a>
## 08. Device pick / create (v1)

[Wireframe](../screens/08-device-pick.html)

- **Purpose:** tie this phone to an existing device record or create a new one, explicitly.
- **Entry:** 05/06 when the phone's stored device id is missing or unknown. **Exits:** Home; 12b; setup (09-12) for a new account.
- **Layout:**
  1. "Select Device" with text that also fits one candidate (*proposed copy*; desktop: "Multiple devices found on this platform. Please select yours.", `UI/setup/device_registration.rs:629`).
  2. Same-platform devices as radio rows: name, platform, last backup.
  3. "This is a new device" (counts toward the plan).
  4. "Continue" pinned.
  5. Name step: default "iPhone" / "Android phone"; `get_hostname` (`rust/tauri/src/commands.rs:1009`) returns a placeholder on phones, do not show it.
- **Commands and types:** `resolve_mobile_device` (`rust/tauri/src/commands.rs:914`), `confirm_mobile_device` (`rust/tauri/src/commands.rs:993`), `get_or_create_device` (`rust/tauri/src/commands.rs:486`) (with `CreateLocalDeviceRequest` (`rust/api_types/src/local_device.rs:16`) underneath), `get_capabilities` (`rust/tauri/src/commands.rs:2342`) for `max_devices` in `Capabilities` (`rust/api_types/src/capabilities.rs:15`).
- **States and copy:** loading; load error with Retry; register error in `ErrorAlert`; limit reached goes to 12b instead of an error.
- **Touch and platform:** radio rows are 56 pt; the whole row is the target.
- **Reuse:** `DeviceRegistration` (`UI/setup/device_registration.rs:58`), which already has a mobile branch (`:53`, `:62`).
