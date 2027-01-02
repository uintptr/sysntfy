// The form that sends a message, in the same way as any other program.

const dialog = document.getElementById("send");
const form = dialog.querySelector("form");
const fields = dialog.querySelector("fieldset");
const problem = dialog.querySelector("[role=alert]");
const sent = document.getElementById("sent");

const topic = form.elements.topic;

// Who blocks cookies has no storage either, and gets an error for it.
let storage;
try {
    storage = localStorage;
} catch {
    // The form also works without it.
}

// Most people send to the same topic again.
topic.value = storage?.getItem("topic") ?? "";

function isKnown(name) {
    return [...topic.list.options].some((option) => option.value === name);
}

// The browser only suggests topics that fit to what is in the field. So a topic that is complete makes
// room for all others, and comes back without another choice.
topic.addEventListener("focus", () => {
    if (isKnown(topic.value)) {
        topic.placeholder = topic.value;
        topic.value = "";
        // Otherwise, Enter would not send the form from here.
        topic.required = false;
    }
});

function restoreTopic() {
    topic.value ||= topic.placeholder;
    topic.placeholder = "";
    topic.required = true;
}

topic.addEventListener("blur", restoreTopic);
topic.addEventListener("click", () => topic.showPicker());

document.getElementById("open-send").addEventListener("click", () => {
    sent.textContent = "";
    problem.textContent = "";
    // The dialog first goes to the topic, which then makes room for others.
    const start = topic.value ? form.elements.message : topic;
    dialog.showModal();
    start.focus();
});

let pressed;
dialog.addEventListener("pointerdown", (event) => {
    pressed = event.target;
});

dialog.addEventListener("click", (event) => {
    // The dialog itself is what is around the form. A text that is not sent yet stays in the form.
    // Selecting text can end there as well, which is also a click.
    if ((event.target === dialog && pressed === dialog) || event.target.id === "close-send") {
        dialog.close();
    }
});

form.addEventListener("input", () => {
    problem.textContent = "";
});

form.addEventListener("submit", async (event) => {
    event.preventDefault();
    restoreTopic();
    const message = Object.fromEntries(new FormData(form));
    const button = form.querySelector("[type=submit]");
    // What someone types now would be gone once the message is sent.
    fields.disabled = button.disabled = true;
    problem.textContent = "";
    try {
        // A longer text would be an attachment for the server, which then says that it takes none.
        const limit = Number(form.elements.message.dataset.limit);
        const size = new TextEncoder().encode(message.message).length;
        if (size > limit) {
            throw new Error(`the message has ${size} bytes, and can have ${limit}`);
        }
        const response = await fetch("/", {
            method: "POST",
            headers: { "Content-Type": "application/json" },
            body: JSON.stringify({ ...message, priority: Number(message.priority) }),
        });
        if (!response.ok) {
            // nginx responds with HTML if the server is not there.
            const reply = await response.json().catch(() => ({}));
            throw new Error(reply.error ?? `HTTP status ${response.status}`);
        }
        storage?.setItem("topic", message.topic);
        if (!isKnown(message.topic)) {
            topic.list.append(new Option("", message.topic));
        }
        // Also the priority, or else the next message could be urgent by accident.
        form.reset();
        topic.value = message.topic;
        sent.textContent = `Sent to ${message.topic}`;
        dialog.close();
    } catch (error) {
        // Also outside of the form, which can be closed by now.
        problem.textContent = sent.textContent = `Not sent: ${error.message}`;
    } finally {
        fields.disabled = button.disabled = false;
    }
});
