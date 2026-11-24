// The `back-channel` htmx extension: the channel between the window and the backend of the lapp, as
// htmx-ws is for a WebSocket.
//
// - An element with `back-channel-connect` (or `data-back-channel-connect`) subscribes the window to
//   the messages of the backend, once per window. Every message is HTML in UTF-8; its elements with
//   `hx-swap-oob` are swapped into the elements with their ids.
// - An element with `back-channel-send` (or `data-back-channel-send`) sends to the backend, instead of
//   a request: a form on submit, any other element on click. The message is the JSON object of the
//   values of the form the element is in, and of the element itself if it has a `name`.
//
// `subscribe(on_message)` subscribes with `on_message(Uint8Array)`, `send(Uint8Array)` sends; both
// return promises. The extension works under `hx-ext="back-channel"`.
export function define_back_channel_ext(htmx, subscribe, send) {
    const decoder = new TextDecoder();
    const encoder = new TextEncoder();
    let subscribed = false;

    const has = (elt, name) => elt.hasAttribute(name) || elt.hasAttribute('data-' + name);
    const within = (root, name) => {
        const found = Array.from(root.querySelectorAll(`[${name}], [data-${name}]`));
        return has(root, name) ? [root, ...found] : found;
    };

    function connect(elt) {
        if (subscribed) {
            return;
        }
        subscribed = true;

        Promise.resolve(subscribe(message => htmx.swap(elt, decoder.decode(message), { swapStyle: 'none' })))
            .catch(err => {
                subscribed = false;
                console.error('back-channel: subscription failed', err);
            });
    }

    function message(elt) {
        const form = elt.tagName === 'FORM' ? elt : elt.closest('form');
        const values = form ? Object.fromEntries(new FormData(form)) : {};
        if (elt.name) {
            values[elt.name] = elt.value;
        }
        return encoder.encode(JSON.stringify(values));
    }

    function bind_send(elt) {
        if (elt.backChannelSend) {
            return;
        }
        elt.backChannelSend = true;

        elt.addEventListener(elt.tagName === 'FORM' ? 'submit' : 'click', event => {
            event.preventDefault();
            Promise.resolve(send(message(elt))).catch(err => console.error('back-channel: sending failed', err));
        });
    }

    htmx.defineExtension('back-channel', {
        // htmx processes only the elements it has selectors for: without these, an element with
        // nothing but the attributes of the extension never comes to `onEvent`.
        getSelectors: function () {
            return ['[back-channel-connect]', '[data-back-channel-connect]', '[back-channel-send]', '[data-back-channel-send]'];
        },
        onEvent: function (name, event) {
            if (name !== 'htmx:load' && name !== 'htmx:afterProcessNode') {
                return;
            }
            const root = event.detail.elt;
            if (!(root instanceof Element)) {
                return;
            }

            within(root, 'back-channel-connect').forEach(connect);
            within(root, 'back-channel-send').forEach(bind_send);
        }
    });
}

export { define_back_channel_ext as default };
