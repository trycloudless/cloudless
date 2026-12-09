import path from "path";
import {
  makeTempDir,
  signUpWithLocalFolder,
  startBackupFromDashboard,
  waitForBackedUpFile,
  writeFiles,
  writeReplaceHandoff,
} from "../helpers/account";

// Replacing a computer, part 1 of 2: computer A.
//
// wdio.conf.ts starts this spec's app with its own data dir and the machine id
// `e2e-replace-<run>-a` (CLOUDLESS_E2E_MACHINE_ID, read only by e2e builds).
// The account signs up here, backs up a folder with one file, and the account
// and file details are written to a handoff file for replace-computer-b.e2e.ts,
// which runs next as "a different computer" and replaces this one.
//
// The source and storage folders are left in place on purpose: computer B
// restores from that storage. replace-computer-b.e2e.ts removes them.

describe("Replacing a computer: computer A", function () {
  // Sign-up hashes passwords on the server and the backup may be slow on a
  // cold CI runner.
  this.timeout(600000);

  const sourceDir = makeTempDir("cloudless-replace-source-");
  const storageDir = makeTempDir("cloudless-replace-storage-");
  const fileName = "replace-a-only.txt";
  const content = `Backed up on computer A (${path.basename(sourceDir)})\n`;
  writeFiles(sourceDir, { [fileName]: content });

  it("signs up, backs up a folder and hands the account to computer B", async () => {
    const { email } = await signUpWithLocalFolder({
      name: "Replace A",
      sourceDir,
      storageDir,
      storageName: "Replace storage",
    });
    await startBackupFromDashboard();
    await waitForBackedUpFile(path.basename(sourceDir), fileName);
    writeReplaceHandoff({ email, sourceDir, storageDir, fileName, content });
  });
});
