const content = document.querySelector("#views");
const title = document.querySelector("#view-title");
const statuses = {
    healthy: "Healthy", broken: "Broken", broken_deps: "Broken dependencies", unverified: "Unverified",
};
const date = t => t == null ? "—" : new Date(t * 1000).toISOString().slice(0, 10);
function bytes(n) {
    const i = n ? Math.min(6, Math.floor(Math.log2(n) / 10)) : 0;
    return Number((n / 1024 ** i).toFixed(2)) + " " + ["B","KiB","MiB","GiB","TiB","PiB","EiB"][i];
}
function el(tag, text, cls) {
    const node = document.createElement(tag);
    if (text != null) node.textContent = typeof text === "number" ? text.toLocaleString() : text;
    if (cls) node.className = cls;
    return node;
}
function icon(name, cls) {
    const ns = "http://www.w3.org/2000/svg";
    const svg = document.createElementNS(ns, "svg");
    const use = document.createElementNS(ns, "use");
    // Beside this script, so the icons come from the same cached place.
    use.setAttribute("href", new URL("icons.svg", import.meta.url).pathname + "#" + name);
    svg.setAttribute("aria-hidden", "true");
    if (cls) svg.setAttribute("class", cls);
    svg.append(use);
    return svg;
}
function link(href, label, cls) {
    const a = el("a", label, cls);
    a.href = href;
    return a;
}
async function get(url) {
    const response = await fetch(url);
    if (!response.ok) throw Error(await response.text());
    return response.json();
}
function viewURL(view, parts = []) {
    const params = new URLSearchParams({name: view.name, source: view.source});
    for (const part of parts) params.append("group", part);
    return "/views?" + params;
}
function query(view, parts, more = {}) {
    const q = new URLSearchParams({name: view.name, global: view.source === "global", ...more});
    if (parts.length) q.set("at", parts.map(x => x.replaceAll("~","~0").replaceAll("/","~1")).join("/"));
    return q;
}
function load(view, parts, depth, members = false) {
    return get("/api/view?" + query(view, parts, {depth, members}));
}
function stat(label, value) {
    const item = el("div", null, "view-stat");
    item.append(el("span", label), el("strong", value));
    return item;
}
function totals(group) {
    const box = el("div", null, "view-totals");
    const size = stat("Size", bytes(group.total_bytes));
    size.title = group.total_bytes.toLocaleString() + " bytes";
    box.append(stat("Datasets", group.dataset_count), stat("Files", group.file_count), size);
    return box;
}
function health(group, detailed = false) {
    const distribution = el("div", null, "view-health");
    const meter = el("div", null, "health-bar");
    const legend = el("div", null, "health-labels");
    const labels = [];
    for (const [key, label] of Object.entries(statuses)) {
        const count = group.statuses[key];
        const text = count.toLocaleString() + " " + label;
        const segment = el("span", null, key);
        segment.style.flex = String(count);
        if (count) meter.append(segment);
        labels.push(text);
        legend.append(el("span", text, key));
    }
    const total = group.dataset_count;
    if (!detailed) {
        const percent = total ? Math.round(100 * group.statuses.healthy / total) + "%" : "—";
        distribution.append(el("span", "Healthy"), el("b", percent));
    }
    meter.setAttribute("role", "img");
    meter.setAttribute("aria-label", labels.join(", "));
    meter.title = labels.join(" · ");
    distribution.append(meter);
    if (detailed) distribution.append(legend);
    return distribution;
}
function identity(label, badge, glyph) {
    const row = el("div", null, "identity");
    const tile = el("span", null, "tile");
    tile.append(icon(glyph));
    const name = el("div", null, "name");
    const strong = el("strong", label);
    strong.title = label;
    name.append(strong);
    if (badge) name.append(el("span", badge, "tag"));
    const summary = el("div", null, "summary");
    summary.append(name);
    row.append(tile, summary);
    return row;
}
function search(placeholder, filter) {
    const field = document.querySelector("#view-search").content.firstElementChild.cloneNode(true);
    const input = field.querySelector("input");
    input.placeholder = placeholder;
    input.setAttribute("aria-label", placeholder);
    input.oninput = () => filter(input.value.trim().toLowerCase());
    return field;
}

// Only calculate totals for cards near the viewport. Bound concurrent registry reads.
function summaries() {
    const pending = new Map();
    const queue = [];
    let active = 0;
    function next() {
        while (active < 3 && queue.length) {
            const [card, view] = queue.shift();
            const box = card.querySelector(".view-snapshot");
            active++;
            load(view, [], 0).then(group => {
                box.replaceChildren(totals(group), health(group));
            }).catch(() => {
                box.textContent = "Summary unavailable";
            }).finally(() => { active--; next(); });
        }
    }
    const observer = new IntersectionObserver(entries => {
        for (const entry of entries) {
            if (!entry.isIntersecting || !pending.has(entry.target)) continue;
            observer.unobserve(entry.target);
            queue.push([entry.target, pending.get(entry.target)]);
            pending.delete(entry.target);
        }
        next();
    }, {rootMargin: "200px"});
    return (card, view) => {
        pending.set(card, view);
        observer.observe(card);
    };
}
function catalog(views) {
    const count = el("span", views.length, "counter");
    title.append(count);
    const list = el("div", null, "view-stack");
    const empty = el("p", "No matching views", "empty");
    empty.hidden = true;
    const observe = summaries();
    const cards = views.map(view => {
        const card = link(viewURL(view), null, "dataset-card view-card");
        const row = identity(view.name, view.source, "layers");
        const summary = row.querySelector(".summary");
        if (view.description) summary.append(el("p", view.description));
        if (view.keys.length) summary.append(el("code", view.keys.join("  ›  ")));
        const snapshot = el("div", "Loading totals…", "view-snapshot");
        card.append(row, snapshot, icon("arrow", "open"));
        list.append(card);
        observe(card, view);
        return {card, text: [view.name, view.source, view.owner, view.description, ...view.keys].join(" ").toLowerCase()};
    });
    const field = search("Search views, owners or fields", query => {
        for (const {card, text} of cards) card.hidden = !text.includes(query);
        count.textContent = cards.filter(item => !item.card.hidden).length;
        empty.hidden = count.textContent !== "0";
    });
    title.after(field);
    content.replaceChildren(list, empty);
}
function breadcrumbs(view, parts) {
    const trail = el("div", null, "view-trail");
    trail.setAttribute("role", "navigation");
    trail.setAttribute("aria-label", "View path");
    const back = link("/views", "All views");
    back.prepend(icon("up"));
    trail.append(back);
    [view.name, ...parts].slice(0, -1).forEach((part, i) => {
        const text = part || "(empty)";
        trail.append(icon("chevron"), link(viewURL(view, parts.slice(0,i)), text));
    });
    return trail;
}
function overview(view, group) {
    const panel = el("section", null, "panel view-overview");
    const info = el("div", null, "view-info");
    if (view.description) info.append(el("p", view.description));
    info.append(el("span", [view.owner, view.source + " view", view.plan.scope + " " + view.plan.source].join(" · "), "hint"));
    info.append(el("span", "A view is a saved query. It has no root hash and cannot be a dependency.", "hint"));
    const summary = totals(group);
    if (group.dataset_count) {
        const jump = link("#members", null, "jump-to-members");
        jump.setAttribute("aria-label", "Show all " + group.dataset_count + " matching datasets");
        const datasets = summary.firstElementChild;
        datasets.replaceWith(jump);
        datasets.querySelector("strong").append(icon("down"));
        jump.append(datasets);
    }
    summary.append(stat("Oldest check (UTC)", date(group.oldest_verified_at)), stat("Latest entry (UTC)", date(group.latest_created_at)));
    panel.append(info, summary, health(group, true));
    return panel;
}
// Keep large groups and member lists accessible without rendering thousands of cards.
function collection({heading, items, grid, label, pageSize, key, render}) {
    const section = el("section", null, "view-collection");
    const toolbar = el("div", null, "toolbar");
    const count = el("span", items.length, "counter");
    heading.append(count);
    toolbar.append(heading);
    const list = el("div", null, grid);
    const more = el("button", "Show more " + label);
    const empty = el("p", "No matching " + label, "empty");
    let matches = items;
    function show(start) {
        const end = Math.min(start + pageSize, matches.length);
        for (const item of matches.slice(start, end)) list.append(render(item));
        more.hidden = end >= matches.length;
        more.onclick = () => show(end);
        empty.hidden = !!matches.length;
    }
    if (items.length > pageSize || label === "datasets") {
        toolbar.append(search("Search " + label, query => {
            matches = items.filter(item => key(item).toLowerCase().includes(query));
            count.textContent = matches.length.toLocaleString();
            list.replaceChildren();
            show(0);
        }));
    }
    section.append(toolbar, list, empty, more);
    show(0);
    return section;
}
function groups(view, parts, group) {
    const heading = el("h2", "Group by ");
    heading.append(el("code", view.keys[parts.length]));
    function render([key, child]) {
        const card = link(viewURL(view, [...parts,key]), null, "dataset-card group-card");
        const name = el("div", null, "name");
        name.append(el("strong", key || "(empty)"), icon("chevron"));
        name.title = key;
        const counts = el("div", null, "group-counts");
        counts.append(el("b", child.dataset_count), el("span", child.dataset_count === 1 ? "dataset" : "datasets"),
            el("span", child.file_count.toLocaleString() + (child.file_count === 1 ? " file" : " files") + " · " + bytes(child.total_bytes)));
        card.append(name, counts, health(child));
        return card;
    }
    return collection({heading, items: Object.entries(group.groups), grid: "group-grid",
        label: "groups", pageSize: 8, key: ([key]) => key, render});
}
function members(view, ids) {
    function render(id) {
        const params = new URLSearchParams({id});
        if (view.plan.scope === "global") params.set("global", "true");
        const card = link("/workspace?" + params, null, "dataset-card member-card");
        const split = id.lastIndexOf("@");
        card.append(identity(split < 0 ? id : id.slice(0,split), split < 0 ? "" : id.slice(split+1), "database"), icon("arrow","open"));
        card.title = id;
        return card;
    }
    const section = collection({heading: el("h2", "Datasets"), items: ids, grid: "catalog",
        label: "datasets", pageSize: 48, key: id => id, render});
    section.id = "members";
    section.tabIndex = -1;
    return section;
}
function table(columns, rows) {
    const box = el("div", null, "view-table");
    const grid = el("table");
    const head = el("tr");
    for (const column of columns) head.append(el("th", column));
    grid.append(head);
    box.append(grid);
    const add = cells => {
        const row = el("tr");
        for (const cell of cells) row.append(cell instanceof Node ? cell : el("td", cell));
        grid.append(row);
    };
    rows.forEach(add);
    return {box, add, clear: () => grid.replaceChildren(head)};
}
// The files are read page by page; the search runs in the registry.
function files(view, parts, group) {
    const section = el("section", null, "view-collection");
    const toolbar = el("div", null, "toolbar");
    const heading = el("h2", "Files");
    const count = el("span", group.file_count, "counter");
    heading.append(count);
    const list = table(["Dataset", "Path", "Size", "SHA-256"], []);
    const more = el("button", "Show more files");
    const empty = el("p", "No matching files", "empty");
    let text = "", shown = 0, request = 0;
    async function show(reset) {
        const current = ++request;
        if (reset) shown = 0;
        const page = await get("/api/view/files?" + query(view, parts, {search: text, offset: shown}));
        if (current !== request) return;
        if (reset) list.clear();
        for (const file of page.files) {
            const path = el("td", file.rel_path);
            path.title = file.path;
            const size = el("td", bytes(file.size));
            size.title = file.size.toLocaleString() + " bytes";
            const digest = el("td", file.sha256 ? file.sha256.slice(0, 12) + "…" : "—");
            if (file.sha256) digest.title = file.sha256;
            list.add([el("td", file.dataset_id), path, size, digest]);
        }
        shown += page.files.length;
        count.textContent = page.total.toLocaleString();
        more.hidden = shown >= page.total || !page.files.length;
        empty.hidden = page.total > 0;
        list.box.hidden = !page.total;
    }
    let timer;
    const failed = error => { empty.textContent = error.message; empty.hidden = false; };
    toolbar.append(heading, search("Search files", value => {
        clearTimeout(timer);
        timer = setTimeout(() => { text = value; show(true).catch(failed); }, 250);
    }));
    more.onclick = () => show(false).catch(failed);
    more.hidden = empty.hidden = true;
    section.append(toolbar, list.box, empty, more);
    show(true).catch(failed);
    return section;
}
function cell(value) {
    if (value == null) return "—";
    return typeof value === "object" ? JSON.stringify(value) : value;
}
// How the view is computed: its steps, and what the whole query returns.
function breakdown(view, parts) {
    const panel = el("section", null, "panel view-steps");
    panel.append(el("h2", "Query"));
    const steps = el("ol");
    steps.append(el("li", view.plan.source + "(" + view.plan.scope + ")"));
    for (const step of view.steps) steps.append(el("li", step));
    panel.append(steps);
    if (parts.length || !view.plan.steps.some(step => step.group_by)) return panel;
    const note = el("p", "Loading result…", "hint");
    panel.append(el("h2", "Result"), note);
    get("/api/view/result?" + query(view, [])).then(result => {
        const rows = result.rows.map(row => row.map(cell));
        note.textContent = result.total > rows.length
            ? "First " + rows.length + " of " + result.total.toLocaleString() + " rows. Sums follow the rows of the query: a dataset that appears in several rows is added each time."
            : "Sums follow the rows of the query: a dataset that appears in several rows is added each time.";
        panel.append(table(result.columns, rows).box);
    }).catch(error => { note.textContent = error.message; });
    return panel;
}
async function detail(view, parts) {
    title.textContent = parts.length ? parts.at(-1) || "(empty)" : view.name;
    title.before(breadcrumbs(view, parts));
    document.title = title.textContent + " · Views · DataSpringFlow";
    const leaf = parts.length === view.keys.length;
    const group = await load(view, parts, leaf ? 0 : 1, true);
    content.replaceChildren(overview(view, group));
    if (!group.dataset_count) {
        content.append(el("p", "No datasets match this view.", "empty"), breakdown(view, parts));
        return;
    }
    content.append(members(view, group.members), files(view, parts, group));
    if (!leaf) content.append(groups(view, parts, group));
    content.append(breakdown(view, parts));
    if (location.hash === "#members") document.querySelector("#members").scrollIntoView();
}
async function init() {
    const views = await get("/api/views");
    const params = new URLSearchParams(location.search);
    if (params.has("name")) {
        const selected = views.find(v => v.name === params.get("name") && (!params.has("source") || v.source === params.get("source")));
        if (!selected) throw Error("View not found");
        await detail(selected, params.getAll("group"));
    } else if (views.length) {
        catalog(views);
    } else {
        const empty = el("div", "No saved views", "empty panel");
        empty.append(el("code", "dsf view create --file view.yaml"));
        content.replaceChildren(empty);
    }
}
init().catch(error => {
    content.replaceChildren(el("p", error.message, "empty"), link("/views", "Back to views", "button"));
}).finally(() => content.setAttribute("aria-busy", "false"));
