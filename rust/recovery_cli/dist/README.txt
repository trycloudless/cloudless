cloudless-recover
=================

cloudless-recover restores CloudLess backups from a downloaded copy of your
storage folder with only your recovery key (CLRK-...). It does not need the
CloudLess service, an account or the desktop app, and it never uses the
network.

  cloudless-recover list    --from ./cloudless-backup
  cloudless-recover verify  --from ./cloudless-backup
  cloudless-recover restore --from ./cloudless-backup --out ./restored

It restores files only: file permissions, modification times, symbolic links
and empty folders are not restored.

Full instructions (how to download your storage folder, every option, exit
codes and troubleshooting):
https://github.com/trycloudless/cloudless/blob/main/docs/recovery-cli.md

Check the download against SHA256SUMS from the same release before you run it:
  sha256sum -c --ignore-missing SHA256SUMS        (Linux)
  shasum -a 256 -c --ignore-missing SHA256SUMS    (macOS)

License: GNU AGPL v3, see LICENSE. Source: https://github.com/trycloudless/cloudless
