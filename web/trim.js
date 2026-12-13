// The browser side of the trimmer. The Rust app (DrawnCut.wasm) draws the whole page and asks
// through `Trim.*`; this file plays the video in a hidden <video> (the browser decodes it, with
// sound), uploads each picture into a WebGL texture of the app's canvas, makes the timeline's
// pictures, and saves the trim with Mediabunny (WebCodecs). Nothing leaves the computer.
import * as MB from "./mediabunny.min.js";

let M = null; // the wasm module
let wake = () => {};
let file = null;
let url = "";
let error = "";
let savedName = "";
let savedFile = null;
let texture = null;
let textureId = 0;
let loopStart = 0;
let loopEnd = null;
let thumbRun = 0;
let saving = false; // a trim being encoded: the video open stays until it is done

const video = document.createElement("video");
video.playsInline = true;
video.preload = "auto";
// In the page, out of sight: iPhone Safari decodes no picture for a <video> outside the document.
video.style.cssText = "position:fixed;left:0;top:0;width:1px;height:1px;opacity:0;pointer-events:none";
document.body.appendChild(video);

const picker = document.createElement("input");
picker.type = "file";
picker.accept = "video/*,.mp4,.m4v,.mov,.webm,.mkv";
picker.style.display = "none";
picker.addEventListener("change", () => picker.files[0] && open(picker.files[0]));
document.body.appendChild(picker);

// A video dropped anywhere on the page opens.
addEventListener("dragover", (e) => e.preventDefault());
addEventListener("drop", (e) => {
  e.preventDefault();
  const f = [...(e.dataTransfer?.files || [])].find((f) => f.type.startsWith("video/") || /\.(mp4|m4v|mov|webm|mkv)$/i.test(f.name));
  if (f) open(f);
});

/// The <video>'s picture into the texture the preview draws, then tells the app.
function upload() {
  if (!M || video.readyState < 2) return;
  const gl = M.GL.currentContext.GLctx;
  // Put back exactly what is changed: emscripten keeps its own copy of some of this state.
  const bound = gl.getParameter(gl.TEXTURE_BINDING_2D);
  const active = gl.getParameter(gl.ACTIVE_TEXTURE);
  const unpackBuffer = gl.getParameter(gl.PIXEL_UNPACK_BUFFER_BINDING);
  const alignment = gl.getParameter(gl.UNPACK_ALIGNMENT);
  const flip = gl.getParameter(gl.UNPACK_FLIP_Y_WEBGL);
  const premul = gl.getParameter(gl.UNPACK_PREMULTIPLY_ALPHA_WEBGL);
  gl.activeTexture(gl.TEXTURE0);
  if (!texture) {
    texture = gl.createTexture();
    textureId = M.GL.getNewId(M.GL.textures);
    M.GL.textures[textureId] = texture;
    gl.bindTexture(gl.TEXTURE_2D, texture);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
  }
  gl.bindTexture(gl.TEXTURE_2D, texture);
  gl.bindBuffer(gl.PIXEL_UNPACK_BUFFER, null);
  gl.pixelStorei(gl.UNPACK_ALIGNMENT, 4);
  gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, false);
  gl.pixelStorei(gl.UNPACK_PREMULTIPLY_ALPHA_WEBGL, false);
  gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, gl.RGBA, gl.UNSIGNED_BYTE, video);
  gl.pixelStorei(gl.UNPACK_PREMULTIPLY_ALPHA_WEBGL, premul);
  gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, flip);
  gl.pixelStorei(gl.UNPACK_ALIGNMENT, alignment);
  gl.bindBuffer(gl.PIXEL_UNPACK_BUFFER, unpackBuffer);
  gl.bindTexture(gl.TEXTURE_2D, bound);
  gl.activeTexture(active);
  M._trim_frame(textureId, video.videoWidth, video.videoHeight);
  wake();
}

/// The next picture of the <video>: exactly per frame where the browser can say so (Safari 15.4+,
/// Chrome, Firefox 132+), else every screen refresh while it plays.
const nextFrame = video.requestVideoFrameCallback
  ? (run) => video.requestVideoFrameCallback(run)
  : (run) => requestAnimationFrame(() => (video.paused ? video.addEventListener("play", () => nextFrame(run), { once: true }) : run()));

/// Every picture the <video> shows; past the kept part's end it starts that part again.
function onVideoFrame() {
  if (loopEnd !== null && !video.paused && video.currentTime >= loopEnd) {
    video.currentTime = loopStart;
  }
  upload();
  nextFrame(onVideoFrame);
}
nextFrame(onVideoFrame);
video.addEventListener("seeked", upload);
video.addEventListener("ended", () => {
  if (loopEnd !== null) {
    video.currentTime = loopStart;
    video.play();
  }
});

/// Waits until `v` shows its first picture. iPhone Safari reads only the file's header until a
/// video plays, so it plays muted for a moment (no tap needed for that) and stops at 0.
async function firstFrame(v) {
  await within(new Promise((ok, fail) => {
    v.onloadedmetadata = ok;
    v.onerror = () => fail(new Error("the browser cannot play this video"));
  }), "opening the video");
  if (v.readyState < 2) {
    const muted = v.muted;
    v.muted = true;
    await v.play().catch(() => {});
    v.pause();
    v.muted = muted;
  }
  v.currentTime = 0;
  await within(new Promise((ok) => (v.readyState >= 2 && !v.seeking ? ok() : v.addEventListener("seeked", ok, { once: true }))), "showing the first frame");
}

/// `promise`, or an error naming `step` after 15 s: a stall shows as a message, never as nothing.
const within = (promise, step) =>
  Promise.race([promise, new Promise((_, fail) => setTimeout(() => fail(new Error(`${step} took too long`)), 15000))]);

async function open(f) {
  if (saving) {
    M._trim_busy();
    wake();
    return;
  }
  video.pause();
  loopEnd = null;
  thumbRun++;
  error = "";
  try {
    // A copy in memory: the file on disk may be moved or deleted while the page plays it, and the
    // save reads it again.
    f = new File([await f.arrayBuffer()], f.name, { type: f.type });
    const input = new MB.Input({ source: new MB.BlobSource(f), formats: MB.ALL_FORMATS });
    const track = await within(input.getPrimaryVideoTrack(), "reading the video");
    if (!track) throw new Error("no video in this file");
    const fps = (await within(track.computePacketStats(120), "reading the frame rate")).averagePacketRate;
    const duration = await within(input.computeDuration(), "reading the length");
    // The video open now stays playable until the new one is: back to it if this one fails.
    const old = { url, at: video.currentTime };
    const next = URL.createObjectURL(f);
    video.src = next;
    try {
      await firstFrame(video);
    } catch (e) {
      URL.revokeObjectURL(next);
      if (old.url) {
        video.src = old.url;
        video.currentTime = old.at;
      }
      throw e;
    }
    if (old.url) URL.revokeObjectURL(old.url);
    url = next;
    file = f;
    M._trim_opened(video.videoWidth, video.videoHeight, duration, fps);
    wake();
  } catch (e) {
    error = e?.message || String(e);
    M._trim_failed();
    wake();
  }
}

/// The timeline's pictures, one at a time from a second <video>.
async function thumbnails(times, height) {
  const run = ++thumbRun;
  const v = document.createElement("video");
  v.muted = true;
  v.playsInline = true;
  // In the page, out of sight, as the player: iPhone Safari decodes nothing for a detached video.
  v.style.cssText = video.style.cssText;
  document.body.appendChild(v);
  v.src = url;
  try {
    await firstFrame(v);
  } catch {
    v.remove();
    return;
  }
  const width = Math.max(1, Math.round((height * v.videoWidth) / v.videoHeight));
  const canvas = new OffscreenCanvas(width, height);
  const g = canvas.getContext("2d", { willReadFrequently: true });
  for (const t of times) {
    if (run !== thumbRun) {
      v.remove();
      return;
    }
    await new Promise((ok) => {
      v.onseeked = ok;
      v.currentTime = t;
    });
    g.drawImage(v, 0, 0, width, height);
    const rgba = g.getImageData(0, 0, width, height).data;
    const ptr = M._trim_alloc(rgba.length);
    M.HEAPU8.set(rgba, ptr);
    M._trim_thumb(ptr, width, height);
  }
  v.removeAttribute("src");
  v.remove();
  if (run === thumbRun) {
    M._trim_thumbs_done();
    wake();
  }
}

/// The part from `start` to `end` (seconds), encoded again so it starts and ends on those frames.
async function save(start, end) {
  error = "";
  saving = true;
  // The source and its name, as they are now: the result keeps them whatever opens later.
  const src = file;
  try {
    const input = new MB.Input({ source: new MB.BlobSource(src), formats: MB.ALL_FORMATS });
    const output = new MB.Output({ format: new MB.Mp4OutputFormat({ fastStart: "in-memory" }), target: new MB.BufferTarget() });
    const conversion = await MB.Conversion.init({
      input,
      output,
      trim: { start, end },
      // H.264 takes even sizes only: 1281 x 950 is saved as 1280 x 950.
      video: (track) => ({
        codec: "avc",
        forceTranscode: true,
        width: track.displayWidth & ~1,
        height: track.displayHeight & ~1,
        fit: "fill",
      }),
    });
    // A file without its picture is no trim: any video track left out is an error.
    const lost = conversion.discardedTracks.filter((d) => d.track.type === "video");
    if (!conversion.isValid || lost.length) throw new Error(lost.map((d) => d.reason).join(", ") || "cannot convert");
    conversion.onProgress = (p) => {
      M._trim_progress(p);
      wake();
    };
    await conversion.execute();
    const stem = src.name.replace(/\.[^.]+$/, "");
    savedName = `${stem} trim.mp4`;
    const a = document.createElement("a");
    savedFile = new File([output.target.buffer], savedName, { type: "video/mp4" });
    a.href = URL.createObjectURL(savedFile);
    a.download = savedName;
    a.click();
    setTimeout(() => URL.revokeObjectURL(a.href), 60_000);
    M._trim_saved(1);
  } catch (e) {
    error = e?.message || String(e);
    M._trim_saved(0);
  }
  saving = false;
  wake();
}

window.Trim = {
  /// The app is up: its module and the function that asks for a frame.
  attach(started) {
    M = started.module;
    wake = started.requestFrame;
  },
  pick: () => picker.click(),
  canShare: () => (savedFile && navigator.canShare?.({ files: [savedFile] }) ? "1" : "0"),
  share: () => savedFile && navigator.share({ files: [savedFile], title: savedFile.name }).catch(() => {}),
  seek(s) {
    video.pause();
    loopEnd = null;
    video.currentTime = s;
  },
  play(start, end) {
    loopStart = start;
    loopEnd = end;
    if (video.currentTime < start - 0.001 || video.currentTime >= end) video.currentTime = start;
    video.play();
  },
  pause() {
    video.pause();
    loopEnd = null;
  },
  playing: () => !video.paused,
  time: () => video.currentTime,
  thumbnails,
  save,
  savedName: () => savedName,
  error: () => error,
};
