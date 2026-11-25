import init, * as wasm from "./dist/laplace-front.js";
import define_client_router_ext from '/vendor/htmx/client-router.ext.js';

await init();

async function router(path, event) {
    return await wasm.route(path);
}
define_client_router_ext(htmx, null, "/api", router);

let root_html = wasm.render_root(window.location.pathname);
let html_fragment = document.createRange().createContextualFragment(root_html);
let root = document.getElementById('root');
root.insertBefore(html_fragment, root.firstChild);

htmx.process(root);

wasm.init();

// The lapps change while the launcher is away: windows open, backends start on requests.
const refresh = () => htmx.trigger(document.body, 'refresh-lapps');
window.addEventListener('focus', refresh);
document.addEventListener('visibilitychange', () => {
    if (document.visibilityState === 'visible') {
        refresh();
    }
});
