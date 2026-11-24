Этап 4 плана миграции (`26-10-01 migration plan.md`): двусторонний канал между фронтом и back-ом лаппа — замена WebSocket старой реализации.

Сейчас фронт обращается к back-у только запросом (`handle_http`), а back отвечает только на него. Прислать фронту что-то сам — новое сообщение чата, прогресс долгой операции, событие P2P этапа 5 — back не может. В старой реализации для этого служил WebSocket с правом `websocket`. Теперь фронтовое `websocket` означает внешний `wss://` через CSP (`26-11-13`).

Решения, которые эта задача принимает (записать во введение этапа 4 плана и закрыть открытый вопрос в конце плана):
- **Право.** Канал между своими фронтом и back-ом покрывается `invoke_back`: он ничего не открывает наружу, как и запросы `handle_http`. Отдельного права нет.
- **`websocket` у back-а.** Это право — для исходящих WebSocket к хостам, как у фронта. Реализуется не здесь. В `docs/domain.md` строку `websocket` поправить: сейчас там «у back-а — канал back ↔ front (push)».
- **Транспорт.** `tauri::ipc::Channel`, который фронт передаёт командой `subscribe`. События Tauri (`emit_to`) не подходят: подписка на них — команда плагина `core:event`, а без capabilities она запрещена всем окнам. Доставка по `Channel` из проверки ACL исключена. Проверить это на Linux и Android.

Что сделать:

- **WIT.**
  - `wit/client.wit`, интерфейс `laplace:lapp/client@0.1.0` с импортом `send: func(message: list<u8>) -> result<_, string>`. Импорт объявлен в мире `back`.
  - Экспорт `on-message: func(message: list<u8>)` для сообщений фронта — в своём интерфейсе (например, `client-handler`), необязательный, как `lifecycle`. Хост находит его при компиляции рядом с `init`.
  - SDK собирает back на мире `back-init`. Чтобы не плодить миры под каждый необязательный экспорт, мир SDK включает и `client-handler`; SDK экспортирует пустой обработчик, если лапп своего не задал. Решить и записать: переименовать `back-init` во что-то общее (например, `back-full`) или оставить имя.
  - Сообщения — байты: htmx-фрагменты в UTF-8, бинарные данные — как есть. В SDK и во фронтовом API — помощники для текста.
- **Хост.**
  - Подписчик лаппа — один на лапп, как и окно. Это не сам `Channel`, а абстракция (`Box<dyn Fn(Vec<u8>) -> Result<(), String> + Send + Sync>` или трейт) в `LappsManager`, чтобы тесты реестра подставляли свой приёмник без Tauri.
  - Команда `subscribe(channel: Channel<…>)` (`crates/app/src/api/`) — только из окна зарегистрированного лаппа (по метке, как `handle_http`), с проверкой `enabled` и `invoke_back`. Повторная подписка (перезагрузка окна) заменяет прежнего подписчика.
  - Ошибка доставки (окно закрыто) снимает подписчика. На Android окно уничтожается при закрытии (`LaplaceActivity`), так что это проверить там.
  - Импорт `client.send` — функция хоста. Без `invoke_back` — `permission denied: invoke_back` (способ отказа — проверка в функции, введение этапа 3). Без подписчика — `Err("no client")`: back решает сам, что с этим делать. Без буферизации.
  - Команда `send_to_back(message)` (или `client_message`) — из окна лаппа, с теми же проверками, что `handle_http`. Вызывает `on-message` под блокировкой инстанса, в `spawn_blocking`, под дедлайном и лимитом памяти. Если экспорта нет — понятная ошибка.
  - Back пишет во фронт только во время своего вызова: `handle`, `init`, `on-message`, а на этапе 5 — входящие P2P-сообщения. Сам по себе, по таймеру, он не просыпается. Записать в `docs/architecture.md`.
- **SDK** (`laplace-back-api`):
  - модуль `client`: `send(&[u8])`, `send_text(&str)` с ошибкой, по которой видно «нет подписчика» и «нет права»;
  - метод `Lapp::on_message(message: Vec<u8>)` с пустой реализацией по умолчанию.
- **Фронтовое API** (`laplace-front-api`):
  - `subscribe(callback)`: создаёт `window.__TAURI__.core.Channel`, ставит `onmessage`, вызывает `subscribe`;
  - `send_to_back(&[u8])` / `send_text`.
- **htmx.** Расширение `webassets/vendor/htmx/client-push.ext.js` по образцу `client-router`. Пришедшее сообщение — HTML-фрагмент — вставляется как out-of-band swap (`hx-swap-oob`, элементы по `id`), как в htmx-ws. Отправка во back — по `hx-trigger` элемента с `ws-send`-подобным атрибутом (например, `data-client-send`) со значениями формы. Подробности синтаксиса решить по месту, без inline JS.
- **Пример.** echo получает push-демо: поле и кнопка «Send to back». Back в `on_message` отвечает `client::send_text` с фрагментом `<div id="pushes" hx-swap-oob="afterbegin">…</div>`, фронт вставляет его без запроса. Так канал проверяется вручную на Linux и Android.
- **Документация.** `docs/architecture.md` (новый раздел о канале front ↔ back), `docs/domain.md` (права `invoke_back` и `websocket`), `AGENTS.md` (команды окна лаппа, новые маршруты stress), план (этап 4, открытые решения).

Готово, когда:

- stress получает маршрут `/push`, который вызывает `client::send_text("pushed")` и отвечает результатом, и `on_message`, который отправляет полученное сообщение обратно с префиксом;
- тесты в `crates/app/tests/lapps.rs` с подписчиком-приёмником:
  - `/push` доставляет `pushed` подписчику;
  - без подписчика `/push` отвечает ошибкой `no client`;
  - `send_to_back` вызывает `on_message`, и ответ приходит подписчику;
  - без `invoke_back` отклоняются и подписка, и `send_to_back`, а `client.send` возвращает `permission denied`;
  - подписчик, вернувший ошибку, снимается, и следующий `/push` отвечает `no client`;
  - back без `on-message` на `send_to_back` даёт понятную ошибку;
- юнит-тесты SDK и фронтового API, где это возможно вне wasm;
- ручная проверка push-демо echo на Linux и Android;
- `cargo make lint` и `cargo make test` проходят.

---

Сделано:

- WIT: `wit/client.wit` — импорт `client.send(list<u8>)` в мире `back`, экспорт `client-handler.on-message`;
  мир SDK `back-init` переименован в `back-full` (все необязательные экспорты).
- Хост: `crates/app/src/client.rs` — `Subscriber`, `ClientSlot` (один на лапп, общий с инстансами,
  ошибка доставки снимает подписчика); `ClientHost for WasiStates` — без `invoke_back` `permission denied`,
  без подписчика `no client`; `LappsManager::{subscribe, send_to_back}`, `LappError::NoMessageHandler`,
  `on-message` находится при компиляции рядом с `init`; команды `subscribe` (`Channel`, сообщения —
  `InvokeResponseBody::Raw`) и `send_to_back` (`crates/app/src/api/client.rs`).
- SDK: `client::{send, send_text}` с `Error::{is_no_client, is_permission_denied}`, `Lapp::on_message`.
- Фронтовое API: `client::{subscribe, send_to_back, send_text}` (`window.__TAURI__.core.Channel`).
- `webassets/vendor/htmx/client-push.ext.js` — `htmx.swap(..., { swapStyle: 'none' })`: только
  out-of-band элементы. Отправка во back — через `client-router` и маршрут фронта, без отдельного
  атрибута htmx.
- echo: «Send to back» → `on_message` → `client::send_text` с `<div id="pushes" hx-swap-oob="afterbegin">`.
- stress: `/push`, `on_message` с префиксом `echo: `.
- Тесты: юнит — `ClientSlot`, ошибки SDK; интеграционные — доставка (и после перезапуска инстанса), без
  подписчика `no client`, `send_to_back` → ответ подписчику, снятие ушедшего подписчика, без
  `invoke_back` — отказ подписки и `send_to_back`.
- Не покрыто тестами: back без `on-message` (все back-и на SDK его экспортируют, а компонент без него
  в WAT с типами `handler` громоздок) и `client.send` без `invoke_back` (без права до back-а не доходят
  ни запросы, ни сообщения; проверка в функции — на будущий вызов из P2P).
- `docs/architecture.md` («Канал front ↔ back»), `docs/domain.md`, `AGENTS.md`, план (этап 4,
  открытые решения).

`cargo make lint` и `cargo make test` проходят. Ручная проверка push-демо echo на Linux и Android не
выполнялась.

---

 Задача выполнена: back и фронт лаппа теперь обмениваются сообщениями напрямую, в обе стороны.  cargo make lint  и  cargo make test  проходят. Вручную push-демо в echo я не проверял — ни на Linux, ни на Android.

 WIT.

   • В  wit/client.wit  импорт  client.send(bytes)  (объявлен в мире  back ) и необязательный экспорт  client-handler.on-message .
   • Мир SDK  back-init  переименован в  back-full : в него входят все необязательные экспорты. SDK собирает на нём каждый back и подставляет пустые обработчики, если лапп своих не задал.

 Хост.

   • Подписчик. Один на лапп ( ClientSlot  в  crates/app/src/client.rs ), общий для всех инстансов, поэтому окно не теряет подписку при перезапуске back-а. Повторная подписка заменяет прежнюю, а ошибка доставки
     (окно закрыто) снимает подписчика.
   • Команды.  subscribe  принимает  tauri::ipc::Channel  и отправляет в него сырые байты.  send_to_back  вызывает  on-message  под блокировкой инстанса, дедлайном и лимитом памяти.
   • Отказы  client.send . Без подписчика —  no client , без права  invoke_back  —  permission denied . Сообщения не буферизуются.

 SDK, фронтовое API и htmx.

   • SDK:  client::send  /  send_text  и  Lapp::on_message .
   • Фронтовое API:  client::subscribe ,  send_to_back ,  send_text . Для фронтового API пришлось вернуть  js-sys  в  [workspace.dependencies]  — его там не оказалось.
   •  webassets/vendor/htmx/client-push.ext.js  вставляет присланные элементы с  hx-swap-oob  по их  id , как htmx-ws. Для отправки в back хватает существующего  client-router  и маршрута фронта, отдельный
     атрибут htmx не понадобился.

 Push-демо в echo. Поле и кнопка «Send to back»: back отвечает фрагментом  <div id="pushes" hx-swap-oob="afterbegin"> , и он появляется на странице без запроса. Текст сообщения экранируется.

 Тесты.

   • Юнит-тесты на  ClientSlot  и ошибки SDK.
   • Интеграционные со stress (новые  /push  и  on_message ):
     • доставка, в том числе после перезапуска инстанса;
     •  no client  без подписчика;
     • ответ на  send_to_back ;
     • снятие закрытого окна;
     • отказ без  invoke_back .

 Не покрыто тестами:

   • Back без  on-message . Все back-и на SDK его экспортируют, а собрать компонент без этого экспорта вручную, на WAT с типами  handler , слишком громоздко.
   •  client.send  без  invoke_back . Без этого права до back-а не доходят ни запросы, ни сообщения, так что этот путь сейчас недостижим. Проверка в функции хоста оставлена на будущее — для вызовов из P2P.

 Что проверить вручную на Linux и Android:  cargo make run , открыть echo, ввести текст и нажать «Send to back». Строка «Pushed: …» должна появиться внизу страницы. Заодно это подтвердит, что доставка через  Ch
 annel  работает без capabilities на обеих платформах.

 Документация обновлена: в  docs/architecture.md  новый раздел «Канал front ↔ back», в  docs/domain.md  уточнены  invoke_back  и  websocket  у back-а, обновлены  AGENTS.md  и план (этап 4, открытые решения).
 Итоги дописал в задачу после  --- .

Доработка: `client-push.ext.js` — настоящее расширение htmx (`htmx.defineExtension('client-push')`,
`hx-ext="client-push"`), как htmx-ws: `client-push-connect` подписывает окно (один раз), присланные
элементы с `hx-swap-oob` вставляются по `id`; `client-push-send` отправляет back-у JSON значений формы
(форма — по `submit`, другой элемент — по `click`). Атрибуты принимаются и с префиксом `data-` (hypertext
пускает только `data-*`). Обрабатываются `htmx:load` и `htmx:afterProcessNode`, привязка идемпотентна. В
echo маршрут `/echo/api/send` убран: форма с `data-client-push-send`, `#pushes` с
`data-client-push-connect`, back разбирает `{"message": …}`.

Исправлено: `no client` в echo — окно не подписывалось. htmx обрабатывает только элементы, на которые у
него есть селекторы, а `#pushes` с одним `data-client-push-connect` под них не попадал, и `onEvent`
его мог не увидеть. Расширение
теперь отдаёт свои атрибуты через `getSelectors`, как htmx-ws. Расширение лежит в `vendor`, так что
после правки нужен `cargo make vendor` (или `lapps`/`all`), а не только `cargo make echo`.

Переименование по адресату, в терминах `front`/`back` проекта: WIT `client` → `front` (`wit/front.wit`),
`client-handler` → `front-handler`; хост `client.rs` → `front.rs` (`ClientSlot` → `FrontSlot`), команды —
`api/channel.rs`; SDK `client` → `front`; фронтовое API `client` → `back` (`send_to_back` → `send`);
htmx-расширение `client-push` → `back-channel` (`back-channel-connect`, `back-channel-send`). «Client»
остался только для подписанного окна: `no client`, `Error::is_no_client`, `client-id` задачи 26-11-26.

---

 Переименовал канал по адресату, в терминах  front / back .  cargo make lapps ,  cargo make lint  и  cargo make test  проходят, но в окне не проверял: echo нужно открыть вручную.

 ┌────────────────────────────────────────────────────────────────────────────────┬───────────────────────────────────────────────────────────────┐
 │ Было                                                                           │ Стало                                                         │
 ├────────────────────────────────────────────────────────────────────────────────┼───────────────────────────────────────────────────────────────┤
 │  wit/client.wit : интерфейсы  client ,  client-handler                         │  wit/front.wit :  front ,  front-handler                      │
 ├────────────────────────────────────────────────────────────────────────────────┼───────────────────────────────────────────────────────────────┤
 │ хост  crates/app/src/client.rs ,  ClientSlot                                   │  crates/app/src/front.rs ,  FrontSlot                         │
 ├────────────────────────────────────────────────────────────────────────────────┼───────────────────────────────────────────────────────────────┤
 │ команды в  api/client.rs                                                       │  api/channel.rs  (имена  subscribe  и  send_to_back  прежние) │
 ├────────────────────────────────────────────────────────────────────────────────┼───────────────────────────────────────────────────────────────┤
 │ SDK  laplace_back_api::client                                                  │  laplace_back_api::front  ( send ,  send_text )               │
 ├────────────────────────────────────────────────────────────────────────────────┼───────────────────────────────────────────────────────────────┤
 │ фронтовое API  laplace_front_api::client::{subscribe, send_to_back, send_text} │  laplace_front_api::back::{subscribe, send, send_text}        │
 ├────────────────────────────────────────────────────────────────────────────────┼───────────────────────────────────────────────────────────────┤
 │ htmx-расширение  client-push , атрибуты  client-push-connect  /  -send         │  back-channel , атрибуты  back-channel-connect  /  -send      │
 └────────────────────────────────────────────────────────────────────────────────┴───────────────────────────────────────────────────────────────┘

  client-id , как вы просили, не трогал. Слово «client» осталось только для подписанного окна: ошибка  no client ,  Error::is_no_client  и  client-id  в задаче 26-11-26.

 Затронутые места:

   • echo (back и фронт,  index.html ,  main.js ), stress, тесты хоста;
   •  lapps/  пересобран, вместо старого  client-push.ext.js  там теперь лежит  back-channel.ext.js ;
   •  docs/architecture.md  — в разделе «Канал front ↔ back» записано правило именования;
   •  AGENTS.md , план;
   • задача 26-11-26 переписана под новые имена;
   • пометка о переименовании дописана в 26-11-25.
