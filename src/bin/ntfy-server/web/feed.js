// Shows messages as they arrive. What they say comes from others, so it is only added as text, and
// never as HTML.

const PRIORITIES = { 1: "min", 2: "low", 4: "high", 5: "urgent" };
const RETRY_DELAY = 5_000;
// The server sends something every 45 seconds. Without that, the connection is gone.
const SILENCE_LIMIT = 100_000;

const list = document.getElementById("feed");
const state = document.getElementById("feed-state");

function element(name, className, text) {
    const result = document.createElement(name);
    result.className = className;
    result.textContent = text;
    return result;
}

function render(message) {
    const item = document.createElement("li");
    const date = new Date(message.time * 1000);
    const time = element("time", "", date.toLocaleString(undefined, {
        month: "short", day: "numeric", hour: "numeric", minute: "2-digit",
    }));
    time.dateTime = date.toISOString();
    item.append(element("span", "topic", message.topic));
    const priority = PRIORITIES[message.priority];
    if (priority) {
        item.append(element("span", `priority ${priority}`, priority));
    }
    item.append(time);
    if (message.title) {
        item.append(element("strong", "", message.title));
    }
    item.append(element("p", "", message.message ?? ""));
    if (message.tags) {
        item.append(element("small", "", message.tags.join(", ")));
    }
    // Other addresses, such as those with "javascript:", could do something on this page.
    if (/^https?:\/\//i.test(message.click)) {
        const link = element("a", "", message.click);
        link.href = message.click;
        link.target = "_blank";
        link.rel = "noreferrer";
        item.append(link);
    }
    return item;
}

function show(event, isNew) {
    if (event.event !== "message" && event.event !== "message_delete") {
        return;
    }
    // All updates of a message have the same, and so has its deletion.
    const id = `${event.topic}/${event.sequence_id ?? event.id}`;
    document.getElementById(id)?.remove();
    if (event.event === "message") {
        const item = render(event);
        item.id = id;
        item.classList.toggle("new", isNew);
        list.prepend(item);
    }
    while (list.childElementCount > Number(list.dataset.limit)) {
        list.lastElementChild.remove();
    }
}

function setState(isLive, text) {
    state.classList.toggle("live", isLive);
    state.textContent = text;
}

async function listen() {
    const controller = new AbortController();
    let timer;
    const expectMore = () => {
        clearTimeout(timer);
        timer = setTimeout(() => controller.abort(), SILENCE_LIMIT);
    };
    expectMore();
    try {
        const response = await fetch("/v1/feed", { signal: controller.signal });
        if (!response.ok) {
            throw new Error(`HTTP status ${response.status}`);
        }
        const reader = response.body.pipeThrough(new TextDecoderStream()).getReader();
        let isNew = false;
        let rest = "";
        for (let part = await reader.read(); !part.done; part = await reader.read()) {
            expectMore();
            const lines = (rest + part.value).split("\n");
            // The last line may not be complete yet.
            rest = lines.pop();
            for (const event of lines.map((line) => JSON.parse(line))) {
                if (event.event === "open") {
                    // All that is still there comes again after this.
                    list.replaceChildren();
                    setState(true, "Connected");
                } else if (event.event === "keepalive") {
                    // The first one comes after the old messages.
                    isNew = true;
                }
                show(event, isNew);
            }
        }
    } catch (error) {
        console.warn("The feed stopped:", error);
    }
    clearTimeout(timer);
    setState(false, "Not connected, trying again");
    setTimeout(listen, RETRY_DELAY);
}

listen();
