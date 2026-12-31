import { palette } from "./network.js";
import { drawOverlay } from "./graph-overlay.js";

// The server sends at most `limit` nodes: every dataset of a small registry, or
// the groups of a saved view, one level at a time.
const container = document.querySelector("#network");
if (container) start();

function bytes(n) {
    const i = n ? Math.min(6, Math.floor(Math.log2(n) / 10)) : 0;
    return Number((n / 1024 ** i).toFixed(2)) + " " + ["B", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"][i];
}
// Group names may contain the separator of a group path.
const encode = parts => parts.map(x => x.replaceAll("~", "~0").replaceAll("/", "~1")).join("/");

async function start() {
    const picker = document.querySelector("#view");
    const trail = document.querySelector("#trail");
    const feedback = document.querySelector("#feedback");
    const inspector = document.querySelector("#selected");
    const neighbors = document.querySelector("#neighbors");
    const inspect = document.querySelector("#inspect");
    const find = document.querySelector("#find");
    const datalist = document.querySelector("#nodes");
    const settings = document.querySelector("#settings");
    const controls = settings.elements;
    const panel = settings.closest("details");
    const total = Number(container.dataset.total), limit = Number(container.dataset.limit);

    let views = [];
    try {
        const response = await fetch("/api/views");
        if (response.ok) views = (await response.json()).filter(v => v.keys.length);
    } catch { /* Without views every dataset is a node. */ }
    const key = v => v.source + "/" + v.name;
    for (const v of views) picker.append(new Option(v.name + " · " + v.keys.join(" → "), key(v)));

    const url = new URL(location.href);
    let view = views.find(v => v.name === url.searchParams.get("view") && v.source === url.searchParams.get("source"));
    let parts = view ? url.searchParams.getAll("group") : [];
    // One node per dataset says nothing beyond a few hundred of them.
    if (!view && !url.searchParams.has("view") && total > limit) view = views[0];
    picker.value = view ? key(view) : "";

    let colors = palette();
    let network, drawn, points = [], byId = new Map(), downstream = new Map(), hovered, selected, latest = 0;

    function forces() {
        return {
            gravitationalConstant: -controls.repulsion.valueAsNumber,
            centralGravity: controls.center.valueAsNumber / 100,
            springLength: controls.distance.valueAsNumber,
            springConstant: .045, avoidOverlap: .5, damping: .28,
        };
    }
    const styleNodes = () => points.map(({ id, size, kind }) => ({ id, size, color: colors[kind] }));
    const edgeColor = () => ({ color: colors.line, opacity: .55, inherit: false });
    function message(text) {
        feedback.textContent = text;
        feedback.hidden = !text;
    }

    function address() {
        const next = new URL(location.pathname, location.origin);
        if (view) {
            next.searchParams.set("view", view.name);
            next.searchParams.set("source", view.source);
            for (const part of parts) next.searchParams.append("group", part);
        } else if (total > limit) next.searchParams.set("view", "");
        if (selected && byId.get(selected)?.dataset) next.searchParams.set("id", selected);
        history.replaceState(null, "", next);
    }
    function showTrail() {
        trail.replaceChildren();
        if (!view) return;
        const step = (label, depth) => {
            if (depth === parts.length) return trail.append(Object.assign(document.createElement("strong"), { textContent: label }));
            const button = Object.assign(document.createElement("button"), { textContent: label });
            button.onclick = () => open(parts.slice(0, depth));
            trail.append(button, "›");
        };
        step(view.name, 0);
        parts.forEach((part, i) => step(view.keys[i] + ": " + part, i + 1));
    }
    function open(next) {
        parts = next;
        selected = null;
        load();
    }

    async function load(wanted) {
        const mine = ++latest;
        const query = new URLSearchParams();
        if (view) {
            query.set("view", view.name);
            query.set("global", view.source === "global");
            if (parts.length) query.set("at", encode(parts));
        }
        message("");
        container.setAttribute("aria-busy", "true");
        let graph;
        try {
            const response = await fetch("/api/graph?" + query);
            if (mine !== latest) return;
            if (!response.ok) throw Error(await response.text());
            graph = await response.json();
        } catch (error) {
            if (mine === latest) message(error.message || "Could not load the graph.");
            return;
        } finally {
            if (mine === latest) container.removeAttribute("aria-busy");
        }
        draw(graph);
        showTrail();
        if (wanted && byId.has(wanted)) select(wanted);
        else {
            if (wanted) message("Dataset not found in this graph.");
            select(null);
        }
        if (graph.hidden) {
            message("Showing " + graph.nodes.length.toLocaleString() + " of " +
                (graph.nodes.length + graph.hidden).toLocaleString() + (view ? "." : ". Choose a view to group them."));
        }
    }

    function draw(graph) {
        network?.destroy();
        hovered = null;
        byId = new Map();
        downstream = new Map(graph.nodes.map(n => [n.id, []]));
        const upstream = new Map(graph.nodes.map(n => [n.id, []]));
        for (const { from, to } of graph.edges) {
            downstream.get(from).push(to);
            upstream.get(to).push(from);
        }
        const names = new Map();
        for (const n of graph.nodes) names.set(n.label, (names.get(n.label) ?? 0) + 1);
        points = graph.nodes.map(n => {
            const links = [...upstream.get(n.id), ...downstream.get(n.id)];
            const dataset = n.kind === "root" || n.kind === "derived";
            return {
                ...n, links, dataset, upstream: upstream.get(n.id),
                // A group is named by its key, a dataset by its full ID.
                name: dataset || n.kind === "broken" ? n.id : n.label,
                label: n.kind === "group" ? n.label + " (" + n.datasets.toLocaleString() + ")"
                    : dataset && names.get(n.label) > 1 ? n.id : n.label,
                size: n.kind === "group" ? 9 + Math.min(30, 3.2 * Math.log2(1 + n.datasets))
                    : 6 + Math.min(24, 5 * Math.sqrt(links.length)),
            };
        }).sort((a, b) => b.links.length - a.links.length || b.datasets - a.datasets);
        for (const point of points) byId.set(point.id, point);
        datalist.replaceChildren(...points.map(p => new Option(p.name, p.name)));
        const has = kind => points.some(p => p.kind === kind);
        document.querySelector("#missing").hidden = !has("broken");
        document.querySelector("#grouped").hidden = !has("group");
        document.querySelector("#elsewhere").hidden = !has("outside");
        for (const kind of ["root", "derived"]) {
            document.querySelector(`.legend [data-kind=${kind}]`).hidden = !has(kind);
        }

        const seeds = seedPositions(points, container.clientWidth > container.clientHeight);
        const nodes = drawn = new vis.DataSet(styleNodes().map(node => ({ ...node, ...seeds.get(node.id) })));
        const edges = graph.edges.map(({ from, to, count }) => ({ from, to, width: 1.7 + Math.min(5, Math.log2(count)) }));
        network = new vis.Network(container, { nodes, edges }, {
            nodes: { shape: "dot", borderWidth: 0, chosen: false },
            edges: { color: edgeColor(), width: 1.7, smooth: false, chosen: false },
            layout: { randomSeed: 13, improvedLayout: false },
            physics: {
                barnesHut: forces(),
                stabilization: { iterations: 500, fit: false },
            },
            interaction: { hover: true, hoverConnectedEdges: false, selectConnectedEdges: false, zoomSpeed: .5 },
        });
        network.on("afterDrawing", ctx => {
            drawOverlay(ctx, network, points, colors, hovered ?? selected, controls.labels.valueAsNumber);
        });
        network.once("stabilized", () => fit(selected));
        network.on("click", event => select(event.nodes[0]));
        network.on("doubleClick", event => enter(event.nodes[0]));
        network.on("hoverNode", ({ node }) => { hovered = node; network.redraw(); });
        network.on("blurNode", () => { hovered = null; network.redraw(); });
        network.on("dragStart", () => { hovered = null; });
        updateSettings();
    }
    // A group opens into its subgroups, and at the last level into its datasets.
    function enter(id) {
        const point = byId.get(id);
        if (point?.kind === "group") open([...parts, point.name]);
    }

    function fit(id, animate = false) {
        if (!network || !points.length) return;
        // Keep the immediate neighborhood visible, including on a narrow canvas.
        const group = id ? [id, ...byId.get(id).links] : points.map(p => p.id);
        const positions = network.getPositions(group);
        const xs = group.map(key => positions[key].x), ys = group.map(key => positions[key].y);
        const left = Math.min(...xs), right = Math.max(...xs);
        const top = Math.min(...ys), bottom = Math.max(...ys);
        const scale = Math.min(1.05, (container.clientWidth - 140) / (right - left || 1),
            (container.clientHeight - 200) / (bottom - top || 1));
        const position = { x: (left + right) / 2, y: (top + bottom) / 2 };
        const motion = animate && !matchMedia("(prefers-reduced-motion: reduce)").matches;
        network.moveTo({ position, scale, animation: motion ? { duration: 250 } : false });
    }
    new ResizeObserver(() => {
        if (!network) return;
        network.setSize("100%", "100%");
        fit(selected);
    }).observe(container);

    function showLinks(title, items) {
        const heading = document.createElement("h3");
        heading.textContent = title + " (" + items.length + ")";
        neighbors.append(heading);
        for (const id of items) {
            const link = document.createElement("button");
            link.className = "related";
            link.textContent = byId.get(id).name;
            link.onclick = () => select(id);
            neighbors.append(link);
        }
    }
    function select(id) {
        hovered = null;
        const wasSelected = selected;
        selected = id;
        inspector.hidden = !id;
        address();
        if (!id) {
            find.value = "";
            if (wasSelected) fit();
            return;
        }
        const point = byId.get(id);
        if (find.value) find.value = point.name;
        document.querySelector("#what").textContent = point.kind === "group" ? "Group details"
            : point.kind === "outside" ? "Outside this graph" : "Dataset details";
        inspector.querySelector("h3").textContent = point.name;
        document.querySelector("#attributes").textContent =
            point.kind === "group" ? [
                point.datasets.toLocaleString() + " datasets", bytes(point.bytes),
                point.internal.toLocaleString() + " dependencies inside",
            ].join(" · ")
            : point.kind === "outside" ? "Datasets that are not part of what this graph shows."
            : point.about ?? "Not found in this registry";
        inspect.hidden = !point.dataset && point.kind !== "group";
        inspect.querySelector("span").textContent = point.kind === "group" ? "Open group" : "Open workspace";
        if (point.kind === "group") {
            inspect.href = "#";
            inspect.onclick = event => { event.preventDefault(); enter(id); };
        } else {
            inspect.onclick = null;
            inspect.href = "/workspace?id=" + encodeURIComponent(id);
        }
        neighbors.replaceChildren();
        showLinks("Upstream", point.upstream);
        showLinks("Downstream", downstream.get(id));
        inspector.scrollTop = 0;
        fit(id, Boolean(wasSelected));
    }

    document.addEventListener("themechange", () => {
        colors = palette();
        drawn?.update(styleNodes());
        network?.setOptions({ edges: { color: edgeColor() } });
    });
    container.addEventListener("pointerleave", () => { hovered = null; network?.redraw(); });
    document.querySelector("#close").onclick = () => select(null);
    document.addEventListener("pointerdown", e => {
        if (!panel.contains(e.target)) panel.open = false;
    });
    document.addEventListener("keydown", e => {
        if (e.key !== "Escape") return;
        if (panel.open) panel.open = false;
        else select(null);
    });
    picker.onchange = () => {
        view = views.find(v => key(v) === picker.value);
        open([]);
    };

    function search() {
        const term = find.value.trim().toLowerCase();
        if (!term) return select(null);
        const match = points.find(p => p.name === find.value) ?? points.find(p => p.name.toLowerCase().includes(term));
        message("");
        if (match) select(match.id);
        else message("Nothing in this graph matches. Search every dataset on the overview.");
    }
    find.form.onsubmit = event => { event.preventDefault(); search(); };
    find.oninput = () => {
        message("");
        if (!find.value || points.some(p => p.name === find.value)) search();
    };
    const zoom = factor => network?.moveTo({ scale: network.getScale() * factor });
    document.querySelector("#plus").onclick = () => zoom(1.25);
    document.querySelector("#minus").onclick = () => zoom(.8);
    document.querySelector("#fit").onclick = () => selected ? select(null) : fit();
    function updateSettings(name) {
        if (!network) return;
        if (name === "labels") return network.redraw();
        if (!name || name === "arrows") {
            // Between groups the direction is the whole message, so it always shows.
            const enabled = controls.arrows.checked || points.some(p => p.kind === "group");
            network.setOptions({ edges: { arrows: { to: { enabled, scaleFactor: .55 } } } });
        }
        if (name !== "arrows") network.setOptions({ physics: { barnesHut: forces() } });
    }
    settings.oninput = event => updateSettings(event.target.name);
    settings.onreset = () => requestAnimationFrame(() => updateSettings());

    load(url.searchParams.get("id"));
}

// Start each connected component separately. DFS keeps branches adjacent on
// a ring around the most connected node before the force simulation runs.
function seedPositions(points, wide) {
    const unseen = new Map(points.map(p => [p.id, p]));
    const components = [];
    for (const { id } of points) {
        if (!unseen.has(id)) continue;
        const group = [], stack = [id];
        while (stack.length) {
            const node = stack.pop();
            if (!unseen.has(node)) continue;
            group.push(node);
            const links = unseen.get(node).links;
            for (let i = links.length - 1; i >= 0; i--) stack.push(links[i]);
            unseen.delete(node);
        }
        components.push(group);
    }
    const cols = Math.round(Math.sqrt(components.length * (wide ? 1.5 : .6))) || 1;
    const rows = Math.ceil(components.length / cols);
    // Datasets without any dependency need no room for edges.
    const largest = Math.max(1, ...components.map(group => group.length));
    const spacing = (largest > 1 ? 220 : 110) * Math.sqrt(largest);
    const positions = new Map();
    components.forEach((group, i) => {
        const x = (i % cols - (cols - 1) / 2) * spacing;
        const y = (Math.floor(i / cols) - (rows - 1) / 2) * spacing;
        group.forEach((id, j) => {
            const angle = 2 * Math.PI * j / Math.max(1, group.length - 1);
            const radius = j ? Math.sqrt(group.length) * 80 : 0;
            positions.set(id, { x: x + radius * Math.cos(angle), y: y + radius * Math.sin(angle) });
        });
    });
    return positions;
}
