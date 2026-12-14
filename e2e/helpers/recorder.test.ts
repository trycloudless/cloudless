/**
 * Unit tests for the pure parts of `recorder.ts`: the ffmpeg concat script
 * (real-time frame durations), the recording stats, names, the on/off switch
 * and the ffmpeg arguments. Run with `npm run test:unit`.
 */

import { test } from "node:test";
import assert from "node:assert/strict";

import { concatScript, ffmpegArgs, recordingEnabled, recordingStats, safeName } from "./recorder";

test("recording is off unless E2E_RECORD=1", () => {
  assert.equal(recordingEnabled({}), false);
  assert.equal(recordingEnabled({ E2E_RECORD: "0" }), false);
  assert.equal(recordingEnabled({ E2E_RECORD: "true" }), false);
  assert.equal(recordingEnabled({ E2E_RECORD: "1" }), true);
});

test("concat script shows each frame until the next one was taken", () => {
  // Frames 0.5 s then 1.2 s apart (a slow screenshot): the video keeps real time.
  const script = concatScript([
    { file: "frame-000001.png", at: 1000 },
    { file: "frame-000002.png", at: 1500 },
    { file: "frame-000003.png", at: 2700 },
  ]);
  assert.equal(
    script,
    [
      "ffconcat version 1.0",
      "file 'frame-000001.png'", "duration 0.500",
      "file 'frame-000002.png'", "duration 1.200",
      "file 'frame-000003.png'", "duration 0.500",
      // The demuxer drops the last duration unless the last file is repeated.
      "file 'frame-000003.png'",
    ].join("\n") + "\n",
  );
  assert.equal(concatScript([]), "");
});

test("stats give the real frame rate and PNG size range", () => {
  const s = recordingStats(
    [
      { file: "a", at: 0 },
      { file: "b", at: 500 },
      { file: "c", at: 1000 },
      { file: "d", at: 2000 },
    ],
    [100, 300, 200, 250],
    1,
  );
  assert.equal(s.frames, 4);
  assert.equal(s.durationMs, 2000);
  assert.equal(s.fps, 1.5);
  assert.equal(s.medianIntervalMs, 500);
  assert.equal(s.minPngBytes, 100);
  assert.equal(s.maxPngBytes, 300);
  assert.equal(s.failedShots, 1);
  assert.equal(recordingStats([], [], 0).fps, 0);
});

test("safe names keep letters and digits only", () => {
  assert.equal(safeName("Backup progress views > samples (all 3)"), "backup-progress-views-samples-all-3");
  assert.equal(safeName("!!!"), "test");
});

test("ffmpeg makes a small H.264 MP4 no wider than 1280 px", () => {
  const args = ffmpegArgs("in.ffconcat", "out.mp4");
  assert.ok(args.includes("libx264"));
  assert.equal(args[args.indexOf("-crf") + 1], "30");
  assert.match(args[args.indexOf("-vf") + 1], /scale='min\(1280,iw\)':-2/);
  assert.match(args[args.indexOf("-vf") + 1], /format=yuv420p/);
  assert.equal(args[args.length - 1], "out.mp4");
});
