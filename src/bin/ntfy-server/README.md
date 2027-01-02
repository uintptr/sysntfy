# Server

A server for the apps in this repository, in one small program. It understands the requests of
[ntfy](https://ntfy.sh) that they need, and so other programs for ntfy can use it too. It has
three things that ntfy does not have: [questions](#questions), [pictures of topics](#pictures-of-topics),
and notifications on [our own iPhone app](#iphone) without Google's Firebase.

**There are no logins.** Everyone who can reach the server can read and write all topics, so keep it in
your own network.

## What works

- Sending with headers, in the address, or as JSON, as in
  [ntfy's documentation](https://docs.ntfy.sh/publish/): title, priority, tags, Markdown, click, icon,
  buttons, links to attachments, delays, updates with a sequence ID, and `Cache: no`.
- Marking as read and deleting, for everyone who listens.
- [Listening and polling](https://docs.ntfy.sh/subscribe/api/) as a stream of JSON (`/topic/json`), with
  `since`, `scheduled`, and filters.

In a browser, the address of the server shows a start page with its version, some numbers, and a chart of
how many messages there were in the last hour, in the last days, or in any other time until now. It can
also send messages. With `live-feed: true` in `server.yml`, it also shows all messages as they arrive. This
is off by default: without logins, everyone who can open the page can then read the messages and names of
all topics. Whoever knows these can also send and delete messages, and answer questions, such as one of
`ntfy ask` that a script waits for.

**All requests with their arguments** are on the page `/documentation` of the server, such as
`https://ntfy.example.com/documentation`. The same is at `/openapi.json` for programs, in the
[OpenAPI](https://www.openapis.org) format. To try out requests, download it, and import the file into a
program such as [Postman](https://www.postman.com). Web pages such as the Swagger editor can only show it:
browsers do not let them read anything from this server. That is on purpose, since without logins, every
page that you visit could otherwise read your topics.

## What is different from ntfy

- No web page for messages, users, access tokens, limits per visitor, metrics, or UnifiedPush.
- No uploads of files, emails, phone calls, or templates. Such messages are refused, instead of arriving
  without them.
- Listening only works as JSON, not as `/sse`, `/raw`, or `/ws`. In the settings of the official Android
  app, choose the JSON stream as the connection protocol.
- Delays are durations (`30m`, `2 days`), Unix times, or times such as `2027-01-31T10:00:00Z`, but not
  words such as `tomorrow, 10am`.
- A request needs a `Content-Length`. nginx adds it.
- There is no encryption (HTTPS), which is the job of nginx.

Settings of ntfy that do not exist here are in the log when the server starts. If a setting or the
database asks for logins, it does not start, because everyone could read everything. Settings are only read
from `server.yml`, and not from environment variables such as `NTFY_BASE_URL`.

## Deploy

It is one static program in a stock `alpine` container. [cross](https://github.com/cross-rs/cross) builds it,
here for ARM, as `target/aarch64-unknown-linux-musl/release/ntfy-server`:

```sh
cross build --release --package ntfy-server --target aarch64-unknown-linux-musl     # Or x86_64
```

For the first time, copy the two files in `deploy/` to a directory on the server, and the program to
`app/ntfy` in it. Then run this there:

```sh
cp server.example.yml server.yml                  # Then change base-url in it
sudo install -d -o 65534 -g 65534 -m 700 data     # 65534 is "nobody", the user in the container
docker compose up -d
```

nginx passes requests on to `127.0.0.1:2586`:

```nginx
location / {
    proxy_pass http://127.0.0.1:2586;
    proxy_read_timeout 3m;
}
```

For an update, build again, replace `app/ntfy`, and run `docker compose restart`. Copy it with `rsync`,
since `scp` cannot overwrite a program that is running. Then `docker compose logs --tail 20 ntfy` says
which build is running:

```
INFO Listening on [::]:2586, sysntfy 1.0.11 (da859f2), iPhones on, upstream off
```

### Instead of ntfy, and back

The program takes the place of ntfy: it has the same settings, the same databases, and starts with the
same command. So replace ntfy's program with it, and keep the old one:

```sh
mv app/ntfy app/ntfy-go
cp /path/to/the/new/ntfy app/ntfy
docker compose restart
```

Messages, including those for later, and phones are still there. To go back, do the same with the other
program. That is also why the phones are in a file called `auth-file`.

## iPhone

The server sends notifications to our own iPhone app, through Apple:

- **Apple does not see what a message says.** A notification only has the ID of the message and hashes of
  its topic and sequence ID. The app then fetches the message from this server.
- **Deleted and read messages are removed from the phone** after two seconds. This takes another
  notification. It has no sound, does not light up the screen, and the app takes it away right after iOS
  showed it. Apple made silent notifications for this, but iOS often holds those back for many minutes.
  Each new message also takes along all removals that are waiting.
- **Failed notifications are tried again** after 5 s, 30 s, 2 min and 10 min.
- Messages sent with `Firebase: no` do not go to phones, also if they have a delay.

What waits to be sent is only in memory. After a restart of the server, the app finds out about removals
that it missed the next time it asks the server for news.

### Setup

1. In the Apple developer account, under "Certificates, Identifiers & Profiles" > "Keys", create a key
   with the "Apple Push Notifications service (APNs)". Download the `.p8` file (this is only possible
   once) and put it in `data/`, readable only for 65534. Never commit it.
2. Set `base-url`, `auth-file`, and the four settings that start with `apns-` in `server.yml`. The ID of
   the key is part of the name of its file, and the team ID is under "Membership details".
3. Remove `upstream-base-url`, unless the official iPhone app is used with this server as well.

### How the app registers

It uses ntfy's `POST /v1/devices`, with every change of its token or its topics:

```json
{
  "id": "d_...",
  "fid": "<device token from Apple, in hex>",
  "platform": "apns",
  "version": "1.0.0",
  "delivery": "device",
  "topics": [{"topic": "backups"}]
}
```

- `id` comes from the response to the first registration, and is left out there.
- `platform` is `apns-sandbox` for an app that was installed by Xcode, and `apns` otherwise.
- `DELETE /v1/devices/<id>` ends it.

A notification has this next to Apple's own fields. All of them can be missing:

```json
{
  "ntfy": {
    "topic": "<sha256 of https://ntfy.example.com/backups>",
    "message_id": "<message to fetch with /backups/json?poll=1&id=...>",
    "time": 1735689600,
    "remove": {"<notification to remove>": 1735689660}
  }
}
```

When the app connects with `since`, a `keepalive` follows right after the messages that it missed.
Without this, the app would only know after 45 s that there are no more, and until then count ones that
the server does not have anymore.

A notification without a `message_id` is only about removals, and the app has to take it away too.

The identifier of a notification on the phone is the sha256 of `<topic>/<sequence ID>`, where the message
ID takes the place of a missing sequence ID. `remove` has such identifiers, with the time when the message
was deleted or read. Apple can deliver this late, so the app keeps a notification whose message has a later
`time`.

## Questions

A message can ask something, and everyone who can write to its topic can answer. A question is one of the
[`actions`](https://docs.ntfy.sh/publish/#action-buttons) of a message, in JSON:

```sh
curl https://ntfy.example.com -d '{
  "topic": "deploy",
  "message": "Install the update now?",
  "actions": [{"action": "question", "choices": ["Yes", "No"], "timeout": 300}]
}'
```

| Field | Meaning |
|---|---|
| `choices` | Up to 10 answers to choose from, with up to 100 characters each |
| `multiple` | `true` if more than one of them can be picked |
| `text` | `true` if the answer can be typed. Together with `choices`, this is for another answer |
| `timeout` | How many seconds the question can be answered. Without it, that is as long as the server has the message |

The server adds `deadline`, the Unix time when the timeout is over. There is one question per message, and
it cannot be sent with `Cache: no`.

To answer, use the ID of the message:

```sh
curl https://ntfy.example.com/deploy/hwQ2YpKdmg/answer -d '{"choices": ["Yes"]}'     # Or {"text": "Later"}
```

Only the first answer counts. The others get the status 409, or 410 if the question is not open anymore:
its time is over, it was deleted, or there is an update of the message.

The answer goes to everyone who listens to the topic as a `message_clear` event, so the notification goes
away everywhere:

```json
{
  "id": "Zk3vPq8LxWtn", "time": 1735689660, "event": "message_clear", "topic": "deploy",
  "sequence_id": "hwQ2YpKdmg", "message": "Yes",
  "actions": [{"id": "j2Ks81hQpz", "action": "answer", "clear": false, "choices": ["Yes"]}]
}
```

`choices` has what was picked, `value` what was typed, and `message` is both as text. If nobody answers in
time, the same event comes without an answer. To wait for it, listen to
`/deploy/json?since=<ID of the question>`.

## Pictures of topics

Each topic can have a picture. Messages that are sent without an icon get it as their icon, so every app
that shows icons shows it. The iPhone shows it in the notification, in place of the app's icon.

Choose a folder for them in `server.yml`, and restart the server, which creates it:

```yaml
topic-icon-dir: "/data/icons"
```

Then set the pictures in the [settings of the apps](../../../README.md#pictures), with
[`ntfy`](../../../README.md#ntfy-command-line), or with any other program:

| Command | Request |
|---|---|
| `ntfy icon list` | `GET /v1/icons` |
| `ntfy icon set mytopic disk.png` | `PUT /v1/icons/mytopic`, with the file as the body |
| `ntfy icon delete mytopic` | `DELETE /v1/icons/mytopic` |

A picture is a PNG or JPEG file of at most 1024 by 1024 pixels and 1 MB. It should be square, with at least
180 by 180 pixels. Notifications on the iPhone cut it to a circle.

The folder has one file for each topic, such as `mytopic.png` or `mytopic.jpg`, which you can also put there
yourself. A new picture counts from the next message on. Older messages keep their icon if the app has it
already, and otherwise show the new one.

The folder has to belong to the user of the server, as it does if the server creates it. If it belongs to
someone else, the server replaces it if it is empty. Otherwise, the log has a warning, and messages still
get the pictures in it that the server can read. This lets the commands change them:
`sudo chown -R 65534:65534 data/icons`.

## How it works

There is no `async`: each connection has a thread, and one lock in `src/hub.rs` covers everything that
happens. An event is stored first, and then goes to everyone who listens, so each client gets it once.

| File | Content |
|---|---|
| `src/http.rs` | HTTP/1.1, one request per connection |
| `src/api.rs`, `src/request.rs` | The addresses, and the many ways to write a setting of a message |
| `src/welcome.rs`, `src/web.rs`, `web/` | The start page, and what all pages share |
| `openapi.yaml`, `src/documentation.rs` | The documentation. Only change `openapi.yaml`, from which the server makes the rest. The tests fail if it does not match the code |
| `src/publish.rs`, `src/actions.rs`, `src/question.rs` | From a request to a message |
| `src/hub.rs`, `src/store.rs` | What happens, and ntfy's database of messages |
| `src/icons.rs` | Pictures of topics |
| `src/apns.rs`, `src/apns/`, `src/devices.rs` | iPhones |
| `src/upstream.rs` | ntfy.sh, for the official iPhone app |
