import init, * as wasm from "/dist/front.js";
import define_client_router_ext from '/vendor/htmx/client-router.ext.js';
import define_back_channel_ext from '/vendor/htmx/back-channel.ext.js';

await init();

async function router(path, event) {
    return await wasm.router(path);
}
define_client_router_ext(htmx, "/api", null, router);
define_back_channel_ext(htmx, wasm.subscribe, wasm.send);

let root_html = wasm.render_root(window.location.pathname);
let html_fragment = document.createRange().createContextualFragment(root_html);
let root = document.getElementById('root');
root.insertBefore(html_fragment, root.firstChild);

htmx.process(root);

// An element with `data-open-link` asks the host to open its address in the browser of the system.
document.addEventListener('click', (event) => {
    const link = event.target.closest('[data-open-link]');
    if (link) {
        wasm.open_link(link.dataset.openLink);
    }
});

wasm.init();
