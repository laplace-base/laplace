// The page the host serves at the origin of a lapp to clear what a window has kept there, and tell
// the host: in the cleaning window of a lapp that is gone, which the host then closes, or as the
// first page of the window of a lapp whose decisions say so (`?then=start`), which then goes on to
// the start page of the lapp.

const errors = [];

// How long a storage has to answer: the page reports a failure rather than hang, and the host
// keeps the name as a leftover.
const ANSWER_TIMEOUT_MS = 5000;

function answer(what, promise) {
    return Promise.race([
        promise,
        new Promise((_, reject) =>
            setTimeout(() => reject(new Error(`${what} has not answered in time`)), ANSWER_TIMEOUT_MS),
        ),
    ]);
}

async function step(name, action) {
    try {
        await action();
    } catch (error) {
        errors.push(`${name}: ${error}`);
    }
}

await step("localStorage", () => localStorage.clear());
await step("sessionStorage", () => sessionStorage.clear());

await step("indexedDB", async () => {
    for (const { name } of await answer("the list of the databases", indexedDB.databases())) {
        await answer(
            `the database '${name}'`,
            new Promise((resolve, reject) => {
                const request = indexedDB.deleteDatabase(name);
                request.onsuccess = resolve;
                request.onerror = () => reject(request.error);
                // Nothing else has the database open: the window of the lapp is closed.
                request.onblocked = () => reject(new Error(`the database '${name}' is in use`));
            }),
        );
    }
});

// Not there outside of a secure context: nothing to clear then.
if (globalThis.caches) {
    await step("caches", async () => {
        for (const key of await answer("the list of the caches", caches.keys())) {
            await answer(`the cache '${key}'`, caches.delete(key));
        }
    });
}

if (navigator.serviceWorker) {
    await step("serviceWorker", async () => {
        for (const registration of await answer("the list of the service workers", navigator.serviceWorker.getRegistrations())) {
            await answer("a service worker", registration.unregister());
        }
    });
}

await step("cookies", () => {
    for (const cookie of document.cookie.split(";")) {
        const name = cookie.split("=")[0].trim();
        if (name) {
            document.cookie = `${name}=; expires=Thu, 01 Jan 1970 00:00:00 GMT; path=/`;
        }
    }
});

try {
    await window.__TAURI__.core.invoke("web_data_cleaned", { errors });
} catch (error) {
    console.error("The cleaning is not reported:", error);
}

// The host serves the cleaning page once, so this loads the frontend of the lapp.
if (new URL(import.meta.url).searchParams.get("then") === "start") {
    location.replace("/index.html");
}
