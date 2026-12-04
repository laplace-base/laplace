// The store of TodoMVC on the backend of the Todo lapp: every call is a request to it through the
// `request_lapp` command of the host, which lets it through only if both lapps agree. The interface
// is the one of the original in-memory store, callbacks included; the tasks of Todo have a
// `description` where TodoMVC has a `title`.

const LAPP = "todo";
const encoder = new TextEncoder();
const decoder = new TextDecoder();

/**
 * Sends `action` of the Todo API and gives the tasks it answers with, as TodoMVC items.
 *
 * @param {string} method The HTTP method
 * @param {string} action The path under `/api/` of the Todo lapp
 * @param {*} [body] The JSON body
 */
async function call(method, action, body) {
    const request = {
        method,
        uri: `/api/${action}`,
        version: "HTTP/1.1",
        headers: [{ name: "content-type", value: Array.from(encoder.encode("application/json")) }],
        body: body === undefined ? [] : Array.from(encoder.encode(JSON.stringify(body))),
    };
    const response = await window.__TAURI__.core.invoke("request_lapp", { lapp: LAPP, request });
    const answer = JSON.parse(decoder.decode(new Uint8Array(response.body)));
    if (answer.Error !== undefined)
        throw new Error(answer.Error);

    return answer.List.map((task) => ({ id: task.id, title: task.description, completed: task.completed }));
}

/** The task of Todo for the TodoMVC `item`. */
const task = (item) => ({ id: item.id, description: item.title, completed: item.completed });

/** Runs `request`, then `callback` with what it gives; a failure is only logged. */
function run(request, callback) {
    request
        .then((result) => {
            if (callback)
                callback(result);
        })
        .catch((err) => console.error(`TodoMVC: the request to the lapp '${LAPP}' has failed:`, err));
}

export class Store {
    /**
     * @param {string} name Kept for the interface of the original store; the data is that of Todo
     * @param {function} [callback] Called with the data when it is read
     */
    constructor(name, callback) {
        this._dbName = name;

        if (callback)
            run(call("GET", "list"), (todos) => callback({ todos }));
    }

    /**
     * Finds the items matching `query`, a JS object of property values.
     *
     * @param {object} query The query to match against (i.e. {foo: 'bar'})
     * @param {function} callback The callback to fire with the items found
     */
    find(query, callback) {
        if (!callback)
            return;

        this.findAll((todos) =>
            callback(
                todos.filter((todo) => {
                    for (let q in query) {
                        if (query[q] !== todo[q])
                            return false;
                    }

                    return true;
                })
            )
        );
    }

    /**
     * Retrieves all the items.
     *
     * @param {function} callback The callback to fire with them
     */
    findAll(callback) {
        if (!callback)
            return;

        run(call("GET", "list"), callback);
    }

    /**
     * Saves `updateData`: a new item without `id`, the changed properties of the item `id` with it.
     *
     * @param {object} updateData The data to save
     * @param {function} callback The callback to fire after saving
     * @param {number} [id] The ID of the item to update
     */
    save(updateData, callback, id) {
        if (id) {
            // The back takes a whole task, so the change is laid over the current one.
            const update = async () => {
                const current = (await call("GET", "list")).find((todo) => todo.id === id);
                if (!current)
                    throw new Error(`No task ${id}`);

                return call("POST", "update", task({ ...current, ...updateData, id }));
            };
            run(update(), callback);
        } else {
            // The added item is the one with the newest ID.
            const add = async () => {
                const todos = await call("POST", "add", task({ id: 0, completed: false, ...updateData }));
                const added = todos.reduce((newest, todo) => (todo.id > newest.id ? todo : newest), todos[0]);
                return added ? [added] : [];
            };
            run(add(), callback);
        }
    }

    /**
     * Removes the item `id`.
     *
     * @param {number} id The ID of the item to remove
     * @param {function} callback The callback to fire after removing
     */
    remove(id, callback) {
        run(call("POST", "delete", id), callback);
    }

    /**
     * Removes every item.
     *
     * @param {function} callback The callback to fire after removing them
     */
    drop(callback) {
        const drop = async () => {
            let todos = await call("GET", "list");
            for (const todo of todos)
                todos = await call("POST", "delete", todo.id);

            return todos;
        };
        run(drop(), callback);
    }
}

export default Store;
