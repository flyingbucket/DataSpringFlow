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
        for (const busy of scope.querySelectorAll(".busy[data-since]")) {
            const since = +busy.dataset.since;
            if (since && !busy.dataset.stamped) busy.title += ` · since ${date(since)}`;
            busy.dataset.stamped = "true";
        }
    }
    stamp(document);
    // The page arrives with the mark; only the activity page keeps it current.
    const running = document.querySelector("#active-count");
    function mark(held) {
        running.textContent = held;
        running.hidden = !held;
    }
    const activity = document.querySelector("#activity");
    if (activity) {
        const rows = () => activity.querySelector("#activity-rows");
        mark(+rows().dataset.count);
        setInterval(async () => {
            // A tab nobody looks at does not keep reading the registry.
            if (document.hidden) return;
            const response = await fetch("/ui/activity").catch(() => null);
            if (!response?.ok) return;
            activity.innerHTML = await response.text();
            stamp(activity);
            mark(+rows().dataset.count);
        }, 5000);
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
    // Completions for the word being typed, in a list under the box.
    const offers = document.createElement("ul");
    offers.className = "suggestions";
    offers.setAttribute("role", "listbox");
    offers.hidden = true;
    search.closest(".search").append(offers);
    const LABELS = { dataset: "dataset", spelling: "did you mean" };
    let offered = [], active = -1, asked = 0, offerTimer;
    function close() {
        ++asked;
        offers.hidden = true;
        offered = [];
        active = -1;
    }
    function pick(suggestion) {
        const words = search.value.split(" ");
        words[words.length - 1] = suggestion.text;
        // A key waits for its value; anything else is a finished word.
        const key = suggestion.kind === "key";
        search.value = words.join(" ") + (key ? "" : " ");
        close();
        search.focus();
        load();
        if (key) suggest();
    }
    function highlight() {
        [...offers.children].forEach((item, i) => item.setAttribute("aria-selected", i === active));
    }
    async function suggest() {
        const mine = ++asked;
        const response = await fetch("/api/suggest?" + new URLSearchParams({ q: search.value })).catch(() => null);
        // An answer for what was in the box a moment ago is not for what is there now.
        if (!response?.ok || mine !== asked) return;
        offered = await response.json();
        active = -1;
        offers.replaceChildren(...offered.map(suggestion => {
            const item = document.createElement("li");
            item.setAttribute("role", "option");
            const text = document.createElement("span");
            text.textContent = suggestion.text;
            const label = document.createElement("small");
            const count = suggestion.datasets === null ? "" : `${suggestion.datasets.toLocaleString()} datasets`;
            label.textContent = [LABELS[suggestion.kind] ?? (suggestion.kind === "key" ? "key" : ""), count].filter(Boolean).join(" · ");
            item.append(text, label);
            // mousedown, not click: the box must not lose focus first and close the list.
            item.addEventListener("mousedown", event => {
                event.preventDefault();
                pick(suggestion);
            });
            return item;
        }));
        offers.hidden = !offered.length;
    }
    search.addEventListener("keydown", event => {
        if (offers.hidden) return;
        if (event.key === "ArrowDown" || event.key === "ArrowUp") {
            event.preventDefault();
            const step = event.key === "ArrowDown" ? 1 : -1;
            // One step past either end is the box itself, with nothing marked.
            active = (active + 1 + step + offered.length + 1) % (offered.length + 1) - 1;
            highlight();
        } else if (event.key === "Enter" && active >= 0) {
            event.preventDefault();
            pick(offered[active]);
        } else if (event.key === "Escape") {
            // A search box clears itself on Escape; here it only closes the list.
            event.preventDefault();
            close();
        }
    });
    search.addEventListener("blur", close);

    function filter() {
        clearTimeout(timer);
        timer = setTimeout(load, 150);
        clearTimeout(offerTimer);
        offerTimer = setTimeout(suggest, 120);
    }
    shown();
    search.addEventListener("input", filter);
    // The totals of roots and derived datasets filter the list like the type
    // menu does. Pressing the one that is on shows every type again.
    const cards = document.querySelectorAll(".metric[data-kind]");
    const press = () => {
        for (const card of cards) card.setAttribute("aria-pressed", card.dataset.kind === kind.value);
    };
    for (const card of cards) {
        card.onclick = () => {
            kind.value = kind.value === card.dataset.kind ? "" : card.dataset.kind;
            press();
            load();
        };
    }
    kind?.addEventListener("change", () => { press(); filter(); });
    document.querySelector("#reset").onclick = () => {
        search.value = "";
        if (kind) kind.value = "";
        press();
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
    window.addEventListener("pageshow", () => { press(); if (search.value || kind?.value) load(); });
    const layouts = document.querySelectorAll("[data-view]");
    for (const button of layouts) {
        button.onclick = () => {
            document.querySelector("#datasets").classList.toggle("list", button.dataset.view === "list");
            layouts.forEach(item => item.setAttribute("aria-pressed", item === button));
        };
    }
});
