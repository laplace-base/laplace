// The window of the probe: every button is a request to its backend through the `handle_http`
// command of the host, and what comes back — an answer, an error, a pushed message — is a line of
// the list, with the time it has taken.

import { handle_http, send_to_back } from "/vendor/laplace/front-api.js";

const { invoke, Channel } = window.__TAURI__.core;
const decoder = new TextDecoder();
const log = document.getElementById("log");

/** The text of bytes the host gives: an `ArrayBuffer`, or an array of numbers where the IPC is JSON. */
const text = (bytes) =>
    decoder.decode(bytes instanceof ArrayBuffer || ArrayBuffer.isView(bytes) ? bytes : Uint8Array.from(bytes));

/** Adds a line to the list; the returned function fills in how it has ended. */
function line(title) {
    const item = document.createElement("li");
    item.className = "pending";
    item.textContent = `${title} …`;
    log.prepend(item);

    const started = performance.now();
    return (kind, result) => {
        const elapsed = Math.round(performance.now() - started);
        item.className = kind;
        item.textContent = `${title} → ${result} (${elapsed} ms)`;
    };
}

/** The path of a button: `{id}` is the value of the input `id`. */
const path = (template) => template.replace(/\{(\w+)\}/g, (_, id) => document.getElementById(id).value);

async function request(path) {
    const done = line(`/${path}`);
    try {
        const response = await handle_http({ uri: `/api/${path}` });
        done("ok", `${response.status} ${text(response.body)}`);
    } catch (err) {
        done("error", err);
    }
}

async function send(message) {
    const done = line(`send '${message}'`);
    try {
        await send_to_back(message);
        done("ok", "sent");
    } catch (err) {
        done("error", err);
    }
}

async function subscribe() {
    const done = line("subscribe");
    const channel = new Channel();
    channel.onmessage = (message) => line("pushed")("pushed", text(message));
    try {
        await invoke("subscribe", { channel });
        done("ok", "subscribed");
    } catch (err) {
        done("error", err);
    }
}

/** Megabytes, with a digit after the point. */
const megabytes = (bytes) => (bytes / (1 << 20)).toFixed(1);

/** The byte `index` of a body of the probe. */
const pattern = (index) => index % 251;

/** The first place where `bytes` are not the body of the probe, if there is one. */
function mismatch(bytes, length) {
    if (bytes.length !== length) return `${bytes.length} bytes instead of ${length}`;
    for (let index = 0; index < length; index++)
        if (bytes[index] !== pattern(index)) return `byte ${index} is ${bytes[index]}, not ${pattern(index)}`;
    return null;
}

/**
 * A body of `size` megabytes through the backend: sent and got back (`echo`), only sent (`size`) or
 * only got (`bytes`). What comes back is checked byte by byte.
 */
async function body(kind, size) {
    const length = Math.round(size * (1 << 20));
    const done = line(`${kind} ${megabytes(length)} MB`);
    try {
        const sent = new Uint8Array(kind === "bytes" ? 0 : length);
        for (let index = 0; index < sent.length; index++) sent[index] = pattern(index);

        const started = performance.now();
        const uri = kind === "bytes" ? `/api/bytes?n=${length}` : `/api/${kind}`;
        const response = await handle_http({ method: "POST", uri, body: sent });
        const elapsed = Math.round(performance.now() - started);

        if (kind === "size") {
            const told = Number(text(response.body));
            done(told === length ? "ok" : "error", `the backend got ${told} bytes, the call took ${elapsed} ms`);
        } else {
            const wrong = mismatch(response.body, length);
            done(wrong ? "error" : "ok", wrong ?? `${megabytes(response.body.length)} MB as sent, the call took ${elapsed} ms`);
        }
    } catch (err) {
        done("error", err);
    }
}

/** The highest absolute sample of `ms` milliseconds of the sound of `stream`: 0 is silence, 1 the loudest. */
async function peak(stream, ms) {
    const context = new AudioContext();
    try {
        await context.resume();
        const analyser = context.createAnalyser();
        context.createMediaStreamSource(stream).connect(analyser);
        const samples = new Float32Array(analyser.fftSize);
        const end = performance.now() + ms;
        let peak = 0;
        while (performance.now() < end) {
            await new Promise((resolve) => setTimeout(resolve, 40));
            analyser.getFloatTimeDomainData(samples);
            for (const sample of samples) peak = Math.max(peak, Math.abs(sample));
        }
        return peak;
    } finally {
        await context.close();
    }
}

/** Asks the webview for the devices of `constraints`: the tracks it gives, or the error of the refusal. */
async function capture(title, constraints) {
    const done = line(title);
    try {
        if (!navigator.mediaDevices) throw new Error("the window has no navigator.mediaDevices");
        const stream = await navigator.mediaDevices.getUserMedia(constraints);
        try {
            const tracks = stream.getTracks().map((track) => `${track.kind} '${track.label}'`);
            if (constraints.audio) tracks.push(`peak ${(await peak(stream, 2000)).toFixed(3)}`);
            done("ok", tracks.join(", "));
        } finally {
            for (const track of stream.getTracks()) track.stop();
        }
    } catch (err) {
        done("error", `${err.name}: ${err.message}`);
    }
}

/** A second of a 440 Hz tone as a WAV file: 16-bit mono, 8 kHz. */
function tone() {
    const rate = 8000;
    const wav = new DataView(new ArrayBuffer(44 + rate * 2));
    const ascii = (offset, text) => [...text].forEach((ch, index) => wav.setUint8(offset + index, ch.charCodeAt(0)));
    ascii(0, "RIFF");
    wav.setUint32(4, 36 + rate * 2, true);
    ascii(8, "WAVEfmt ");
    wav.setUint32(16, 16, true);
    wav.setUint16(20, 1, true);
    wav.setUint16(22, 1, true);
    wav.setUint32(24, rate, true);
    wav.setUint32(28, rate * 2, true);
    wav.setUint16(32, 2, true);
    wav.setUint16(34, 16, true);
    ascii(36, "data");
    wav.setUint32(40, rate * 2, true);
    for (let index = 0; index < rate; index++)
        wav.setInt16(44 + index * 2, Math.sin((2 * Math.PI * 440 * index) / rate) * 8000, true);
    return new Blob([wav], { type: "audio/wav" });
}

/** Plays a sound the window has as bytes through an `<audio>` element: from a `blob:` URL. */
async function play() {
    const done = line("audio from blob:");
    const url = URL.createObjectURL(tone());
    const audio = new Audio();
    // What the policy of the window does not let through is told by this event, not by the element.
    const violated = (event) => done("error", `the policy of the window: ${event.violatedDirective} ${event.blockedURI}`);
    document.addEventListener("securitypolicyviolation", violated, { once: true });
    try {
        await new Promise((resolve, reject) => {
            audio.addEventListener("ended", resolve, { once: true });
            audio.addEventListener("error", () => reject(new Error(audio.error?.message || "the element has failed")), {
                once: true,
            });
            audio.src = url;
            audio.play().catch(reject);
        });
        done("ok", `played ${audio.duration.toFixed(1)} s`);
    } catch (err) {
        done("error", `${err.name}: ${err.message}`);
    } finally {
        document.removeEventListener("securitypolicyviolation", violated);
        URL.revokeObjectURL(url);
    }
}

const devices = { microphone: { audio: true }, camera: { video: true }, both: { audio: true, video: true } };
for (const [id, constraints] of Object.entries(devices))
    document.getElementById(id).addEventListener("click", () => capture(id, constraints));

for (const button of document.querySelectorAll("button[data-body]"))
    button.addEventListener("click", () => body(button.dataset.body, Number(document.getElementById("megabytes").value)));
for (const button of document.querySelectorAll("button[data-path]"))
    button.addEventListener("click", () => request(path(button.dataset.path)));
document.getElementById("send").addEventListener("click", () => send(document.getElementById("message").value));
document.getElementById("play").addEventListener("click", play);
document.getElementById("clear").addEventListener("click", () => log.replaceChildren());

subscribe();
