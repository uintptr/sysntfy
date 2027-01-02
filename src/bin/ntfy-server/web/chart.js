// Writes the times of the chart in the time zone of the browser, and changes its period in place. A new
// page would go back to the top, and start the feed again.

const bubble = document.querySelector(".bubble");
const times = new Intl.DateTimeFormat(undefined, {
    weekday: "short", month: "short", day: "numeric", hour: "numeric", minute: "2-digit",
});

function writeTimes() {
    for (const time of bubble.querySelectorAll("time")) {
        time.textContent = times.formatRange(time.dataset.start * 1000, time.dataset.end * 1000);
    }
}

let request = new AbortController();

bubble.addEventListener("submit", async (event) => {
    event.preventDefault();
    const address = `/?${new URLSearchParams(new FormData(event.target, event.submitter))}`;
    // An older choice could otherwise arrive later, and replace this one.
    request.abort();
    request = new AbortController();
    const { signal } = request;
    try {
        const response = await fetch(address, { headers: { Accept: "text/html" }, signal });
        const page = new DOMParser().parseFromString(await response.text(), "text/html");
        const chart = page.querySelector(".bubble");
        // Who reads the table wants to go on with it.
        chart.querySelector(":scope > details").open = bubble.querySelector(":scope > details").open;
        bubble.replaceChildren(...chart.childNodes);
        writeTimes();
        bubble.querySelector("[aria-current]").focus({ preventScroll: true });
        history.replaceState(null, "", address);
    } catch {
        // The browser then shows what is wrong.
        if (!signal.aborted) {
            location.assign(address);
        }
    }
});

// Firefox stops all requests when someone leaves the page, which must not lead back to it.
window.addEventListener("beforeunload", () => request.abort());

let pressStart;
document.addEventListener("pointerdown", (event) => {
    pressStart = event.target;
});

// The form for other times is like a menu, which closes with a click next to it. Selecting its number
// can end there as well, which is also a click.
document.addEventListener("click", (event) => {
    const menu = bubble.querySelector(".periods details");
    if (!menu.contains(event.target) && !menu.contains(pressStart)) {
        menu.open = false;
    }
});

writeTimes();
