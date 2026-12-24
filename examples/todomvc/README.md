# TodoMVC

The classic [TodoMVC](https://todomvc.com) as a lapp with a frontend only, in vanilla JS without a
build step: its tasks are those of the Todo lapp (`examples/todo`), which it reaches with the
`request_lapp` command of the host.

## Sources

- `front/webassets/{app,controller,helpers,model,template,view}.js`, `app.css`, `index.html` — the
  `javascript-es6` example of [tastejs/todomvc](https://github.com/tastejs/todomvc/tree/7c64d8f4cdbd1f42e96b7cdbdc23821c6f2667d6/examples/javascript-es6/src)
  (commit `7c64d8f`, MIT), loaded as ES modules instead of a webpack bundle: the imports name their
  `.js` files, `app.js` starts on `load` without the hot reload, `index.html` links the styles and
  the module itself.
- `front/webassets/store.js` — written anew: the interface of the original in-memory store, on the
  Todo API (`list`, `add`, `update`, `delete`; `description` there is `title` here).
- `front/webassets/todomvc-app.css` — `todomvc-app-css` 2.4.3 (CC-BY-4.0), and
  `todomvc-base.css` — `todomvc-common` 1.0.5 (MIT), copied: the policy of the lapp window lets no
  CDN in.

## Running

`cargo make todomvc` deploys it; the Todo lapp has to be built too (`cargo make todo`). Both lapps
have to agree to the requests. The user decides on the pages of the lapps in the launcher:

- **TodoMVC**, the caller — «Permissions»: requests to other lapps; «Requests between lapps»: the
  rule `GET, POST /api/*` to `todo` and, if Todo is installed under another name, the lapp of this
  device that `todo` is;
- **Todo**, the called one — «Permissions»: its database and requests of other lapps; «Requests
  between lapps»: the rule that TodoMVC asks for is offered there, to be allowed.

What the launcher writes is the user files, which can be written by hand as well:

`lapps/config/todomvc.toml` — the caller, within what its manifest asks for:

```toml
[allowed.permissions]
front = ["lapps_outgoing"]

[[allowed.lapp_requests]]
lapp_name = "todo"
outgoing = [{ request = "/api/*" }]
```

If Todo is installed under another name, say `todo-2`, the caller binds it with `target = "todo-2"`
next to `lapp_name = "todo"`; the decisions of `todo-2` then name `todomvc` as below.

`lapps/config/todo.toml` — the called one, with nothing in its manifest:

```toml
[allowed.permissions]
front = ["invoke_back"]
back = ["database", "lapps_incoming"]

[[allowed.lapp_requests]]
lapp_name = "todomvc"
incoming = [{ methods = ["get", "post"], request = "/api/*" }]
```
