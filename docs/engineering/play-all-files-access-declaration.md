# Play Console: All files access declaration

> Last updated: 2026-12-29

CloudLess for Android declares `MANAGE_EXTERNAL_STORAGE` ("All files
access"). Google Play treats it as a restricted permission: an app that
declares it must fill in the **Permissions declaration** form, or the
release is rejected. This page is the checklist for that form. It holds no
account details; sign in to the Play Console with the CloudLess developer
account.

Items marked *to verify* depend on the current Play Console screens or
policy text; check them against the live form and the Play policy page
"Use of All files access (MANAGE_EXTERNAL_STORAGE) permission" before
submitting.

## 1. Where the form is

1. Play Console › CloudLess › **App content** (Policy and programs ›
   App content). *To verify: the menu name.*
2. **Sensitive app permissions** › **All files access** › Start / Manage.
3. The form appears after an app bundle that declares the permission is
   uploaded to any track (internal testing is enough). Fill it in before
   sending that release for review.

## 2. Core function

Pick the permitted use that matches: **file management / backup and
restore** (*to verify: the exact list item wording*, the policy names
"backup and restore apps" among the permitted uses).

Core-function statement (paste and adjust):

> CloudLess is an end-to-end encrypted backup app. The user chooses
> folders on their phone (for example Camera, Pictures, Documents or a
> folder on an SD card); CloudLess reads every file in those folders,
> encrypts it on the phone and uploads it to the user's own storage. It
> later restores files back to the same folders or to Download/CloudLess.
> Backing up and restoring the user's chosen folders is the app's core
> function, and it needs to read and write any file type in them, including
> files created by other apps.

## 3. Why scoped storage is not enough

Points for the "why a less broad permission won't work" field:

- **Any file type, made by any app.** The MediaStore APIs only list media
  (images, video, audio) and, since Android 11, an app cannot see other
  apps' non-media files through them. A backup of Documents or Download
  must include PDFs, office files, archives and app exports.
- **Storage Access Framework is not a fit for unattended backup.** A
  document tree grant cannot be given for the root of shared storage, the
  Download folder or Android/data (Android 11+), grants can be lost when
  the folder moves, and reading through `DocumentsContract` is much slower
  for tens of thousands of photos. Backups must run on folders by path, and
  the same path rules as the desktop app keep a device's backup namespace
  stable.
- **Restore to the original folder.** Restoring a photo back into
  `DCIM/Camera` or a document back into its folder needs write access to
  that path; through MediaStore the app could only write new media items
  it owns, not put arbitrary files back where they were.
- **Integrity.** The app checksums the bytes it reads; reading through a
  media provider that may rewrite or redact metadata would make the backup
  differ from the file on the phone.
- The app reads only the folders the user picked; it does not scan the
  whole device and sends no file content or names to the CloudLess server
  in plaintext.
- **No media permissions on top.** All files access is the only storage
  permission the app requests: no `READ_MEDIA_IMAGES`, `READ_MEDIA_VIDEO`,
  `READ_MEDIA_VISUAL_USER_SELECTED` or `READ_EXTERNAL_STORAGE`, and no
  `ACCESS_MEDIA_LOCATION`. Files are read by path, not through MediaStore,
  so the media permissions would grant nothing more. Reads under All files
  access are not redacted either: on a Samsung phone with Android 17
  (29 Dec 2026) a geotagged photo backed up with `ACCESS_MEDIA_LOCATION`
  revoked restored byte for byte, GPS tags included, so the app no longer
  asks for it.

## 4. In-app rationale (exact wording)

The app asks for All files access only when the user adds a folder or uses
Photos & videos, through the shared sheet in
`rust/leptos_ui/src/mobile/folder_access_sheet.rs`. The wording comes from
`rust/leptos_ui/src/mobile/copy.rs`; if the copy changes, update the form
and this page.

- Title (`FOLDER_ACCESS_TITLE`): "Allow access to your files"
- Body (`FOLDER_ACCESS_BODY`): "To back up a folder, CloudLess needs
  Android’s “All files access”. It reads only the folders you choose.
  Files are encrypted on this phone before upload."
- Buttons: "Open settings" (`FOLDER_ACCESS_OPEN`) and "Not now"
  (`FOLDER_ACCESS_NOT_NOW`).
- After a refusal (`FOLDER_ACCESS_DENIED`): "CloudLess can’t back up
  folders without “All files access”. You can still restore files."

"Open settings" sends the user to the system page for this app
(`ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION`, or the all-apps list where
that page is missing); the user turns the
switch on there. The app keeps working without it (restore, Files,
Settings).

## 5. Demo video

Upload an unlisted video link (YouTube or Drive with link sharing). Keep it
short (about 1-2 minutes, *to verify: any length limit*), recorded on a
real phone with a test account, with no real file names or account
details on screen.

Screens to show, in order:

1. Fresh install, sign in with a test account, Backups tab.
2. Tap **Add folder** (or the Photos & videos card): the rationale sheet
   from section 4 appears before anything else.
3. Tap **Open settings**: the system All files access page for CloudLess;
   turn it on, go back.
4. Pick a folder with non-media files (for example `Documents` with a PDF
   and a ZIP), save it, run **Back up now** until it finishes.
5. Files tab: the backed-up files, then restore one to
   `Download/CloudLess` and open it.
6. Optional: Photos & videos, restore a photo to **Original location**,
   then show it in Gallery.
7. Optional: turn All files access off in Settings and show the app
   explaining that backups need it, while restore still works.

## 6. What to expect from review

- Review of the declaration runs with the release review; it often takes
  longer than a normal update (days, sometimes over a week). *To verify:
  current times.*
- A rejection usually names one of: the core function is not clear, the
  video does not show the permission in use, or "a less broad permission
  would work". Answer with section 3 and a clearer video rather than
  removing features.
- Declined declarations block every release that includes the permission,
  including internal testing tracks reaching review. Keep a build without
  the permission ready only if a release must ship urgently (that build
  could restore but not back up folders).
- Re-declaration is needed when the app's core function changes, and the
  form may be re-checked at any later update.
- The app does not request `ACCESS_MEDIA_LOCATION` (see section 3). The
  Data safety form must still say that photo files (which may hold
  location) are collected only as end-to-end encrypted backup content.
  *To verify against the current Data safety questions.*
