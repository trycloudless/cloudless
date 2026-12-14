/**
 * Opt-in frame recorder for the WebdriverIO suite.
 *
 * With E2E_RECORD=1, wdio.conf.ts starts a recorder before each test and
 * stops it after: it saves a WebDriver screenshot (the web view's own
 * snapshot, no screen capture and no Screen Recording permission) about every
 * 500 ms into e2e/_results_/frames/<test>/, then stitches the frames into an
 * H.264 MP4 at e2e/_results_/<test>.mp4 with the installed ffmpeg.
 *
 * Off by default. When E2E_RECORD is not "1" nothing is created and no hook
 * does any work (`recordingEnabled()` is checked first).
 *
 * Frames are taken one at a time (never two requests in flight); if a
 * screenshot takes longer than the interval, the next one starts right away,
 * so the real rate can be lower than 2/s. Each frame's time is kept, and the
 * MP4 shows every frame for the time until the next one, so the video runs
 * in real time whatever the rate. The rate actually reached is written to
 * recording.json next to the frames.
 *
 * Also a command line tool, to re-encode a frames folder:
 *   npx ts-node helpers/recorder.ts _results_/frames/<test> [out.mp4]
 *
 * Environment:
 *   E2E_RECORD=1              turn recording on
 *   E2E_RECORD_INTERVAL_MS    time between frame starts (default 500)
 *   E2E_RECORD_KEEP_FRAMES=1  keep the PNGs after a successful encode
 *   FFMPEG                    ffmpeg binary (default /opt/homebrew/bin/ffmpeg,
 *                             then ffmpeg on PATH)
 *
 * No burned-in clock: the Homebrew ffmpeg build has no `drawtext` filter (no
 * freetype), and drawing text without it would need a new dependency. Frame
 * times are in recording.json instead.
 */

import { spawnSync } from "child_process";
import { existsSync, mkdirSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from "fs";
import path from "path";

/** Where frames and videos go (gitignored). */
export const RESULTS_DIR = path.resolve(__dirname, "../_results_");

/** Largest video width; wider frames are scaled down (keeps MP4s Slack-sized). */
export const MAX_VIDEO_WIDTH = 1280;

/** True when E2E_RECORD=1. Every hook checks this first, so recording off costs nothing. */
export function recordingEnabled(env: NodeJS.ProcessEnv = process.env): boolean {
  return env.E2E_RECORD === "1";
}

/** File-system-safe name for a test ("Backup > runs" -> "backup-runs"). */
export function safeName(title: string): string {
  return (
    title
      .replace(/[^a-z0-9]+/gi, "-")
      .replace(/^-+|-+$/g, "")
      .toLowerCase()
      .slice(0, 120) || "test"
  );
}

/** One saved frame: its file name and when the screenshot came back (ms since epoch). */
export interface Frame {
  file: string;
  at: number;
}

/**
 * ffmpeg concat-demuxer script that shows each frame until the next one was
 * taken, so the video plays in real time. The last frame is listed twice (the
 * demuxer ignores the last duration otherwise) and shown for `lastMs`.
 */
export function concatScript(frames: Frame[], lastMs = 500): string {
  if (frames.length === 0) return "";
  const lines = ["ffconcat version 1.0"];
  frames.forEach((f, i) => {
    const next = frames[i + 1];
    const ms = next ? Math.max(next.at - f.at, 1) : lastMs;
    lines.push(`file '${f.file}'`, `duration ${(ms / 1000).toFixed(3)}`);
  });
  lines.push(`file '${frames[frames.length - 1].file}'`);
  return lines.join("\n") + "\n";
}

/** Summary of a recording: how many frames and how fast they really came. */
export interface RecordingStats {
  frames: number;
  failedShots: number;
  durationMs: number;
  /** Frames per second actually reached. */
  fps: number;
  /** Median time between frames, ms. */
  medianIntervalMs: number;
  /** Smallest and largest PNG in bytes (a blank web view gives tiny PNGs). */
  minPngBytes: number;
  maxPngBytes: number;
}

/** Computes `RecordingStats` from frame times and PNG sizes. Pure. */
export function recordingStats(frames: Frame[], pngSizes: number[], failedShots: number): RecordingStats {
  const durationMs = frames.length > 1 ? frames[frames.length - 1].at - frames[0].at : 0;
  const intervals = frames.slice(1).map((f, i) => f.at - frames[i].at).sort((a, b) => a - b);
  return {
    frames: frames.length,
    failedShots,
    durationMs,
    fps: durationMs > 0 ? ((frames.length - 1) * 1000) / durationMs : 0,
    medianIntervalMs: intervals.length ? intervals[Math.floor(intervals.length / 2)] : 0,
    minPngBytes: pngSizes.length ? Math.min(...pngSizes) : 0,
    maxPngBytes: pngSizes.length ? Math.max(...pngSizes) : 0,
  };
}

/** The ffmpeg binary to use, or an Error saying how to get one. */
export function findFfmpeg(env: NodeJS.ProcessEnv = process.env): string {
  const candidates = [env.FFMPEG, "/opt/homebrew/bin/ffmpeg", "/usr/local/bin/ffmpeg"].filter(Boolean) as string[];
  for (const c of candidates) if (existsSync(c)) return c;
  const which = spawnSync("which", ["ffmpeg"], { encoding: "utf8" });
  if (which.status === 0 && which.stdout.trim()) return which.stdout.trim();
  throw new Error(
    "ffmpeg not found (looked at $FFMPEG, /opt/homebrew/bin/ffmpeg, /usr/local/bin/ffmpeg and PATH). " +
      "Install it (brew install ffmpeg) or set FFMPEG, then re-encode with: " +
      "npx ts-node helpers/recorder.ts <frames-dir>",
  );
}

/** ffmpeg arguments that turn `concatFile` into a small H.264 MP4 at `out`. */
export function ffmpegArgs(concatFile: string, out: string): string[] {
  return [
    "-y",
    "-hide_banner",
    "-loglevel", "error",
    "-f", "concat",
    "-safe", "0",
    "-i", concatFile,
    // At most 1280 px wide, even height, constant 10 fps (frames repeat to
    // fill their time), yuv420p so every player opens it.
    "-vf", `scale='min(${MAX_VIDEO_WIDTH},iw)':-2:flags=lanczos,fps=10,format=yuv420p`,
    "-c:v", "libx264",
    "-preset", "veryfast",
    "-crf", "30",
    "-movflags", "+faststart",
    out,
  ];
}

/**
 * Encodes the frames listed in `<framesDir>/frames.json` (written by the
 * recorder) into `out`. Throws with ffmpeg's message if it fails.
 */
export function encodeFrames(framesDir: string, out: string): void {
  const frames = readFrames(framesDir);
  if (frames.length === 0) throw new Error(`No frames in ${framesDir}`);
  const ffmpeg = findFfmpeg();
  const concatFile = path.join(framesDir, "frames.ffconcat");
  writeFileSync(concatFile, concatScript(frames));
  const res = spawnSync(ffmpeg, ffmpegArgs(concatFile, out), { encoding: "utf8" });
  if (res.status !== 0) {
    throw new Error(`ffmpeg failed (exit ${res.status}): ${res.stderr || res.error?.message}`);
  }
}

/** Frames of a recording folder, from frames.json or else the PNG names (1 per 500 ms). */
function readFrames(framesDir: string): Frame[] {
  const index = path.join(framesDir, "frames.json");
  if (existsSync(index)) {
    return JSON.parse(readFileSync(index, "utf8")) as Frame[];
  }
  return readdirSync(framesDir)
    .filter((f) => f.endsWith(".png"))
    .sort()
    .map((file, i) => ({ file, at: i * 500 }));
}

/** Minimal driver surface the recorder needs (wdio's `browser`). */
export interface ScreenshotDriver {
  takeScreenshot(): Promise<string>;
}

/**
 * Takes screenshots in the background while a test runs. Use `start()` in
 * beforeTest and `await stop()` in afterTest.
 */
export class FrameRecorder {
  private frames: Frame[] = [];
  private pngSizes: number[] = [];
  private failedShots = 0;
  private running = false;
  private loop: Promise<void> | undefined;
  readonly framesDir: string;

  constructor(
    private readonly driver: ScreenshotDriver,
    readonly name: string,
    private readonly intervalMs = Number(process.env.E2E_RECORD_INTERVAL_MS || 500),
  ) {
    this.framesDir = path.join(RESULTS_DIR, "frames", name);
  }

  /** Starts the screenshot loop. */
  start(): void {
    rmSync(this.framesDir, { recursive: true, force: true });
    mkdirSync(this.framesDir, { recursive: true });
    this.running = true;
    this.loop = this.run();
  }

  /** One screenshot every `intervalMs` (from start to start) until stopped. */
  private async run(): Promise<void> {
    while (this.running) {
      const started = Date.now();
      try {
        const png = Buffer.from(await this.driver.takeScreenshot(), "base64");
        if (!this.running) break;
        const file = `frame-${String(this.frames.length + 1).padStart(6, "0")}.png`;
        writeFileSync(path.join(this.framesDir, file), png);
        this.frames.push({ file, at: Date.now() });
        this.pngSizes.push(png.length);
      } catch {
        // A screenshot can fail while the page navigates; count it and go on.
        // Many failures show up in recording.json (failedShots).
        this.failedShots++;
      }
      const wait = this.intervalMs - (Date.now() - started);
      if (wait > 0) await new Promise((r) => setTimeout(r, wait));
    }
  }

  /**
   * Stops the loop, writes frames.json and recording.json, encodes the MP4 and
   * (unless E2E_RECORD_KEEP_FRAMES=1) deletes the PNGs. Returns the MP4 path
   * and the stats, or undefined if no frame was taken.
   */
  async stop(): Promise<{ mp4: string; stats: RecordingStats } | undefined> {
    this.running = false;
    await this.loop;
    const stats = recordingStats(this.frames, this.pngSizes, this.failedShots);
    writeFileSync(path.join(this.framesDir, "frames.json"), JSON.stringify(this.frames, null, 1));
    writeFileSync(path.join(this.framesDir, "recording.json"), JSON.stringify(stats, null, 2));
    if (this.frames.length === 0) return undefined;
    const mp4 = path.join(RESULTS_DIR, `${this.name}.mp4`);
    encodeFrames(this.framesDir, mp4);
    writeFileSync(path.join(RESULTS_DIR, `${this.name}.recording.json`), JSON.stringify({ ...stats, mp4Bytes: statSync(mp4).size }, null, 2));
    if (process.env.E2E_RECORD_KEEP_FRAMES !== "1") {
      for (const f of this.frames) rmSync(path.join(this.framesDir, f.file), { force: true });
    }
    return { mp4, stats };
  }
}

// Command line: npx ts-node helpers/recorder.ts <frames-dir> [out.mp4]
if (require.main === module) {
  const [dir, outArg] = process.argv.slice(2);
  if (!dir) {
    console.error("usage: npx ts-node helpers/recorder.ts <frames-dir> [out.mp4]");
    process.exit(2);
  }
  const out = outArg || path.join(path.dirname(path.resolve(dir)), "..", `${path.basename(dir)}.mp4`);
  try {
    encodeFrames(path.resolve(dir), path.resolve(out));
    console.log(`wrote ${out} (${statSync(out).size} bytes)`);
  } catch (e) {
    console.error((e as Error).message);
    process.exit(1);
  }
}
