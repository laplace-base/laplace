import init, * as wasm from "./dist/laplace-front.js";
import define_client_router_ext from '/vendor/htmx/client-router.ext.js';

await init();

// The values of the form or of `hx-vals` of the element go to the router as a JSON object.
async function router(path, event) {
    const params = event.detail.formData
        ? Object.fromEntries(event.detail.formData)
        : { ...event.detail.parameters };
    return await wasm.route(path, JSON.stringify(params));
}
define_client_router_ext(htmx, null, "/api", router);

// The first render is already in the language of the platform.
await wasm.load_lang();

let root_html = wasm.render_root(window.location.pathname);
let html_fragment = document.createRange().createContextualFragment(root_html);
let root = document.getElementById('root');
root.insertBefore(html_fragment, root.firstChild);

htmx.process(root);

wasm.init();

// The components of every swapped-in content need their client-side setup.
document.body.addEventListener('htmx:afterSettle', () => wasm.reinit());

// The lapps change while the launcher is away: windows open, backends start on requests.
const refresh = () => htmx.trigger(document.body, 'refresh-lapps');
window.addEventListener('focus', refresh);
document.addEventListener('visibilitychange', () => {
    if (document.visibilityState === 'visible') {
        refresh();
    }
});

// A closable message dispatches `wg-close`: removing it is the page's business.
document.addEventListener('wg-close', (event) => event.target.remove());
