// The commands of the host a lapp window calls, for a frontend in JavaScript; a frontend in Rust has
// `laplace-front-api` for the same.
//
// A request and a response go as bytes, not as JSON: a frame
//
//     [ length of the head: u32, little-endian ][ head: JSON ][ body ]
//
// is the body of the command and its answer. The head is the request or the response without its
// body. Where the IPC of the webview carries raw bodies the frame goes as it is; where it does not
// — on Android — the message is JSON and the frame is `{"base64": "…"}` in it, both ways.
//
// A request is `{ method, uri, headers, body }`: `headers` is an array of `{ name, value }`, and a
// header value and the body are a `Uint8Array`, an `ArrayBuffer` or a string (sent as UTF-8); all
// but `uri` may be left out. A response is `{ status, version, headers, body }` with the header
// values and the body as `Uint8Array`.

const encoder = new TextEncoder();
const decoder = new TextDecoder();

/** The header of `request_lapp` with the percent-encoded name of the lapp the request is for. */
const LAPP_HEADER = 'x-lapp-name';

/** The bytes before the head of a frame: its length. */
const PREFIX_LEN = 4;

/** The bytes of a header value or of a body. */
function bytes_of(value) {
    if (value === undefined || value === null) {
        return new Uint8Array(0);
    }
    if (typeof value === 'string') {
        return encoder.encode(value);
    }
    if (value instanceof ArrayBuffer) {
        return new Uint8Array(value);
    }
    if (ArrayBuffer.isView(value)) {
        return new Uint8Array(value.buffer, value.byteOffset, value.byteLength);
    }
    return Uint8Array.from(value);
}

function to_base64(bytes) {
    // In pieces: the arguments of a call are limited.
    const PIECE = 0x8000;
    let binary = '';
    for (let start = 0; start < bytes.length; start += PIECE) {
        binary += String.fromCharCode.apply(null, bytes.subarray(start, start + PIECE));
    }
    return btoa(binary);
}

function from_base64(encoded) {
    const binary = atob(encoded);
    const bytes = new Uint8Array(binary.length);
    for (let index = 0; index < binary.length; index++) {
        bytes[index] = binary.charCodeAt(index);
    }
    return bytes;
}

/**
 * `bytes` as the body of a command: raw bytes that turn into base64 by themselves if the message of
 * the command is sent as JSON. `JSON.stringify` asks a value for its `toJSON` first; without one
 * the bytes would go as an array of numbers.
 */
function binary_body(bytes) {
    // Another view of the same bytes: the `toJSON` is not left on what the caller has.
    const body = new Uint8Array(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    Object.defineProperty(body, 'toJSON', { value: () => ({ base64: to_base64(body) }) });
    return body;
}

/** The bytes a command has answered with: raw, in base64, or as an array of numbers. */
function answer_bytes(answer) {
    if (answer instanceof ArrayBuffer) {
        return new Uint8Array(answer);
    }
    if (ArrayBuffer.isView(answer)) {
        return new Uint8Array(answer.buffer, answer.byteOffset, answer.byteLength);
    }
    if (Array.isArray(answer)) {
        return Uint8Array.from(answer);
    }
    if (answer && typeof answer.base64 === 'string') {
        return from_base64(answer.base64);
    }
    throw new Error('The answer of the host is not bytes');
}

/** The frame of `request`. */
export function encode_request(request) {
    const head = encoder.encode(JSON.stringify({
        method: request.method ?? 'GET',
        uri: request.uri,
        version: request.version ?? 'HTTP/1.1',
        headers: (request.headers ?? []).map(({ name, value }) => ({ name, value: Array.from(bytes_of(value)) })),
    }));
    const body = bytes_of(request.body);

    const frame = new Uint8Array(PREFIX_LEN + head.length + body.length);
    new DataView(frame.buffer).setUint32(0, head.length, true);
    frame.set(head, PREFIX_LEN);
    frame.set(body, PREFIX_LEN + head.length);
    return frame;
}

/** The response of `frame`; its body is a part of the frame, not a copy. */
export function decode_response(frame) {
    if (frame.length < PREFIX_LEN) {
        throw new Error(`The frame of ${frame.length} bytes ends before its head`);
    }
    const body_start = PREFIX_LEN + new DataView(frame.buffer, frame.byteOffset, PREFIX_LEN).getUint32(0, true);
    if (frame.length < body_start) {
        throw new Error(`The frame of ${frame.length} bytes ends before its head: ${body_start} bytes are needed`);
    }
    const head = JSON.parse(decoder.decode(frame.subarray(PREFIX_LEN, body_start)));

    return {
        status: head.status,
        version: head.version,
        headers: head.headers.map(({ name, value }) => ({ name, value: Uint8Array.from(value) })),
        body: frame.subarray(body_start),
    };
}

async function call(command, request, options) {
    const answer = await window.__TAURI__.core.invoke(command, binary_body(encode_request(request)), options);
    return decode_response(answer_bytes(answer));
}

/** Sends `request` to the backend of the lapp; the response. */
export function handle_http(request) {
    return call('handle_http', request);
}

/**
 * Sends `request` to the backend of the lapp `lapp` of the manifest — the one the user has bound the
 * name to, or the one of that name; the response. Both lapps have to agree.
 */
export function request_lapp(lapp, request) {
    return call('request_lapp', request, { headers: { [LAPP_HEADER]: encodeURIComponent(lapp) } });
}

/** Sends `message` — bytes, or a string as UTF-8 — to the backend of the lapp. */
export async function send_to_back(message) {
    await window.__TAURI__.core.invoke('send_to_back', binary_body(bytes_of(message)));
}
