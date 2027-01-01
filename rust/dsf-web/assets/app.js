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

    // Times arrive as Unix seconds and are shown in the reader's own zone.
    const date = seconds => new Date(seconds * 1000).toLocaleString();
    function stamp(scope) {
        for (const time of scope.querySelectorAll("time[data-epoch]")) {
            if (+time.dataset.epoch) time.textContent = date(+time.dataset.epoch);
        }
        for (const mark of scope.querySelectorAll(".busy[data-since]")) {
            const since = +mark.dataset.since;
            if (since && !mark.dataset.stamped) mark.title += ` · since ${date(since)}`;
            mark.dataset.stamped = "true";
        }
    }
    stamp(document);
    const running = document.querySelector("#active-count");
    function count(held) {
        running.textContent = held;
        running.hidden = !held;
    }
    const activity = document.querySelector("#activity");
    if (activity) {
        const rows = () => activity.querySelector("#activity-rows");
        count(+rows().dataset.count);
        setInterval(async () => {
            // A tab nobody looks at does not keep reading the registry.
            if (document.hidden) return;
            const response = await fetch("/ui/activity").catch(() => null);
            if (!response?.ok) return;
            activity.innerHTML = await response.text();
            stamp(activity);
            count(+rows().dataset.count);
        }, 5000);
    } else {
        fetch("/api/activity")
            .then(response => response.ok ? response.json() : null)
            .then(held => held && count(held.count))
            .catch(() => { /* The mark is optional. */ });
    }

    const search = document.querySelector("#search");
    if (!search) return;
    // The server holds the list. A page shows one slice of it and asks for the
    // rest, so its size does not grow with the registry.
    const kind = document.querySelector("#kind");
    const list = document.querySelector("#datasets");
    const count = document.querySelector(".counter");
    const empty = document.querySelector("#empty");
    let latest = 0, timer;
    function shown() {
        const more = list.querySelector("#more");
        const total = Number(more.dataset.total);
        count.textContent = total.toLocaleString();
        empty.hidden = total > 0 || !(search.value.trim() || kind?.value);
        more.onclick = () => load(more.dataset.next);
    }
    async function load(offset = 0) {
        const query = new URLSearchParams({ q: search.value.trim(), kind: kind?.value ?? "", offset });
        // In the workspace the open dataset leads the list and stays marked.
        const sidebar = "sidebar" in list.dataset;
        const open = sidebar && new URLSearchParams(location.search).get("id");
        if (sidebar) query.set("sidebar", "true");
        if (open) query.set("first", open);
        const mine = ++latest;
        const response = await fetch("/ui/datasets?" + query);
        // A slower answer to an earlier search must not replace a newer one.
        if (!response.ok || mine !== latest) return;
        const html = await response.text();
        if (Number(offset)) {
            list.querySelector("#more").remove();
            list.insertAdjacentHTML("beforeend", html);
        } else list.innerHTML = html;
        window.htmx?.process(list);
        stamp(list);
        shown();
    }
    function filter() {
        clearTimeout(timer);
        timer = setTimeout(load, 150);
    }
    shown();
    search.addEventListener("input", filter);
    kind?.addEventListener("change", filter);
    document.querySelector("#reset").onclick = () => {
        search.value = "";
        if (kind) kind.value = "";
        load();
        search.focus();
    };
    document.addEventListener("keydown", event => {
        if (event.key === "/" && !event.ctrlKey && !event.metaKey && !event.altKey && event.target !== search) {
            event.preventDefault();
            search.focus();
        }
    });
    // The browser restores the search box when coming back to the page.
    window.addEventListener("pageshow", () => { if (search.value || kind?.value) load(); });
    const layouts = document.querySelectorAll("[data-view]");
    for (const button of layouts) {
        button.onclick = () => {
            document.querySelector("#datasets").classList.toggle("list", button.dataset.view === "list");
            layouts.forEach(item => item.setAttribute("aria-pressed", item === button));
        };
    }
});
