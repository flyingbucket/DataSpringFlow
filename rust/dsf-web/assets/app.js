const root = document.documentElement;
try {
    if (localStorage.getItem("theme") === "light") root.dataset.theme = "light";
} catch { /* Storage may be disabled. */ }

document.addEventListener("DOMContentLoaded", () => {
    document.querySelector(`nav a[href="${location.pathname}"]`)?.setAttribute("aria-current", "page");
    document.querySelector("#theme").onclick = () => {
        root.dataset.theme = root.dataset.theme === "dark" ? "light" : "dark";
        document.dispatchEvent(new Event("themechange"));
        try { localStorage.setItem("theme", root.dataset.theme); } catch { /* Session only. */ }
    };
    document.querySelector("#refresh")?.addEventListener("click", () => location.reload());

    const search = document.querySelector("#search");
    if (!search) return;
    const kind = document.querySelector("#kind");
    const cards = [...document.querySelectorAll("[data-search]")];
    const count = document.querySelector(".counter");
    function filter() {
        const term = search.value.trim().toLowerCase();
        let visible = 0;
        for (const card of cards) {
            card.hidden = !card.dataset.search.toLowerCase().includes(term) ||
                !!(kind?.value && kind.value !== card.dataset.kind);
            if (!card.hidden) visible++;
        }
        count.textContent = visible;
        document.querySelector("#empty").hidden = !cards.length || visible > 0;
    }
    search.addEventListener("input", filter);
    kind?.addEventListener("change", filter);
    document.querySelector("#reset").onclick = () => {
        search.value = "";
        if (kind) kind.value = "";
        filter();
        search.focus();
    };
    document.addEventListener("keydown", event => {
        if (event.key === "/" && !event.ctrlKey && !event.metaKey && !event.altKey && event.target !== search) {
            event.preventDefault();
            search.focus();
        }
    });
    window.addEventListener("pageshow", filter);
    const layouts = document.querySelectorAll("[data-view]");
    for (const button of layouts) {
        button.onclick = () => {
            document.querySelector("#datasets").classList.toggle("list", button.dataset.view === "list");
            layouts.forEach(item => item.setAttribute("aria-pressed", item === button));
        };
    }
});
