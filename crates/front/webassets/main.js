import init, * as wasm from "/dist/front.js";
import define_client_router_ext from '/vendor/htmx/client-router.ext.js';

await init();

// The values of the form or of `hx-vals` of the element go to the router as a JSON object, with the
// path of the window: the page the request comes from. A name that ends with `[]` is a list: all
// its values go as one, a JSON array.
async function router(path, event) {
    const form = event.detail.formData;
    const params = form ? Object.fromEntries(form) : { ...event.detail.parameters };
    if (form) {
        for (const name of Object.keys(params)) {
            if (name.endsWith('[]')) {
                params[name] = JSON.stringify(form.getAll(name));
            }
        }
    }
    params._location = window.location.pathname;

    // Going to a page: its path becomes the one of the window, so that a reload stays on the page
    // and "back" returns to the one before.
    if (event.detail.elt.hasAttribute('data-nav') && path !== window.location.pathname) {
        try {
            history.pushState(null, '', path);
        } catch (err) {
            console.warn('The path of the window is not changed:', err);
        }
        window.scrollTo(0, 0);
    }

    // Not before the event that asks is over. An answer that needs no command of the host is ready
    // at once, and swapping it in between the listeners of a click would take the pressed element
    // off the page before the listeners of the document — those of the components — see it.
    await new Promise((resolve) => setTimeout(resolve));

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

// "Back" and "forward": the page of the path the window is at now, rendered anew.
window.addEventListener('popstate', () => {
    htmx.ajax('GET', window.location.pathname, { target: '#page', swap: 'innerHTML' });
});

// The lapps change while the launcher is away: windows open, backends start on requests. What the
// current page shows of them comes out of band, asked for by the element that hears this event.
const refresh = () => htmx.trigger(document.body, 'refresh-lapps');
window.addEventListener('focus', refresh);
document.addEventListener('visibilitychange', () => {
    if (document.visibilityState === 'visible') {
        refresh();
    }
});

// A closable message dispatches `wg-close`: removing it is the page's business.
document.addEventListener('wg-close', (event) => event.target.remove());

// A closed drawer gives the focus back to the button that has opened it, which then looks pressed.
// That is for the keyboard, which goes on from the button; after a pointer the focus is let go.
let by_keyboard = false;
document.addEventListener('keydown', () => (by_keyboard = true), true);
document.addEventListener('pointerdown', () => (by_keyboard = false), true);
document.addEventListener('wg-after-hide', (event) => {
    if (event.target.id === 'nav-drawer' && !by_keyboard) {
        document.querySelector('.menu-button')?.blur();
    }
});
