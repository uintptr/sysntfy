// Switches between light and dark. This runs before the page is shown, which would flicker otherwise.

const root = document.documentElement;
const saved = localStorage.getItem("theme");
if (saved) {
    root.dataset.theme = saved;
}

document.addEventListener("click", (event) => {
    if (event.target.id !== "theme") {
        return;
    }
    // Without a choice, it is the theme of the system.
    const theme = root.dataset.theme
        ?? (matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light");
    root.dataset.theme = theme === "dark" ? "light" : "dark";
    localStorage.setItem("theme", root.dataset.theme);
});
