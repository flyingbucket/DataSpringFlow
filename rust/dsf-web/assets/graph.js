import { palette } from "./network.js";
import { drawOverlay } from "./graph-overlay.js";

const container = document.querySelector("#network");
if (container) mount(JSON.parse(container.dataset.datasets));

function mount(datasets) {
    const records = new Map(datasets.map(d => [d.id, d]));
    const downstream = new Map(datasets.map(d => [d.id, []]));
    const edges = [];
    const names = new Map();
    for (const dataset of datasets) {
        names.set(dataset.name, (names.get(dataset.name) ?? 0) + 1);
        for (const dep of dataset.dependencies) {
            if (!downstream.has(dep)) downstream.set(dep, []);
            downstream.get(dep).push(dataset.id);
            edges.push({ from: dep, to: dataset.id });
        }
    }
    document.querySelector("#missing").hidden = downstream.size === records.size;
    const ids = [...downstream.keys()];
    const datalist = document.querySelector("#nodes");
    for (const id of ids) datalist.append(new Option(id, id));

    const points = ids.map(id => {
        const record = records.get(id);
        const upstream = record?.dependencies ?? [];
        const links = [...upstream, ...downstream.get(id)];
        return {
            id, links, upstream,
            label: record && names.get(record.name) === 1 ? record.name : id,
            kind: !record ? "broken" : upstream.length ? "derived" : "root",
            size: 6 + Math.min(24, 5 * Math.sqrt(links.length)),
        };
    }).sort((a, b) => b.links.length - a.links.length);

    const settings = document.querySelector("#settings");
    const controls = settings.elements;
    function forces() {
        return {
            gravitationalConstant: -controls.repulsion.valueAsNumber,
            centralGravity: controls.center.valueAsNumber / 100,
            springLength: controls.distance.valueAsNumber,
            springConstant: .045, avoidOverlap: .5, damping: .28,
        };
    }
    let colors = palette();
    let hovered, selected;
    const styleNodes = () => points.map(({ id, size, kind }) => ({ id, size, color: colors[kind] }));
    const edgeColor = () => ({ color: colors.line, opacity: .55, inherit: false });
    const seeds = seedPositions(points, container.clientWidth > container.clientHeight);
    const nodes = new vis.DataSet(styleNodes().map(node => ({ ...node, ...seeds.get(node.id) })));
    const network = new vis.Network(container, { nodes, edges }, {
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
    document.addEventListener("themechange", () => {
        colors = palette();
        nodes.update(styleNodes());
        network.setOptions({ edges: { color: edgeColor() } });
    });

    const feedback = document.querySelector("#feedback");
    const inspector = document.querySelector("#selected");
    const neighbors = document.querySelector("#neighbors");
    const inspect = document.querySelector("#inspect");
    const find = document.querySelector("#find");
    const panel = settings.closest("details");

    function fit(id, animate = false) {
        // Keep the immediate neighborhood visible, including on a narrow canvas.
        const group = id ? [id, ...downstream.get(id), ...(records.get(id)?.dependencies ?? [])] : ids;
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
    network.once("stabilized", () => fit(selected));
    new ResizeObserver(() => {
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
            link.textContent = id;
            link.onclick = () => select(id);
            neighbors.append(link);
        }
    }
    function select(id) {
        feedback.hidden = true;
        hovered = null;
        const url = new URL(location.href);
        if (id) url.searchParams.set("id", id);
        else url.searchParams.delete("id");
        history.replaceState(null, "", url);
        inspector.hidden = !id;
        const wasSelected = selected;
        selected = id;
        if (!id) {
            find.value = "";
            if (wasSelected) fit();
            return;
        }
        if (find.value) find.value = id;
        const record = records.get(id);
        inspector.querySelector("h3").textContent = id;
        document.querySelector("#attributes").textContent = record ?
            [record.owner, record.scope, record.status].join(" · ") : "Not found in this registry";
        inspect.hidden = !record;
        inspect.href = "/workspace?id=" + encodeURIComponent(id);
        neighbors.replaceChildren();
        if (record) showLinks("Upstream", record.dependencies);
        showLinks("Downstream", downstream.get(id));
        inspector.scrollTop = 0;
        fit(id, Boolean(wasSelected));
    }
    function message(text) {
        feedback.textContent = text;
        feedback.hidden = false;
    }
    network.on("click", event => select(event.nodes[0]));
    network.on("hoverNode", ({ node }) => { hovered = node; network.redraw(); });
    network.on("blurNode", () => { hovered = null; network.redraw(); });
    network.on("dragStart", () => { hovered = null; });
    container.addEventListener("pointerleave", () => { hovered = null; network.redraw(); });
    document.querySelector("#close").onclick = () => select(null);
    document.addEventListener("pointerdown", e => {
        if (!panel.contains(e.target)) panel.open = false;
    });
    document.addEventListener("keydown", e => {
        if (e.key !== "Escape") return;
        if (panel.open) panel.open = false;
        else select(null);
    });
    const initialId = new URL(location.href).searchParams.get("id");
    if (initialId && downstream.has(initialId)) select(initialId);
    else if (initialId) message("Dataset not found in this registry.");

    function search() {
        const term = find.value.trim().toLowerCase();
        if (!term) return select(null);
        const match = downstream.has(find.value) ? find.value : ids.find(id => id.toLowerCase().includes(term));
        if (match) select(match);
        else message("No matching dataset. Try another name or tag.");
    }
    find.form.onsubmit = event => { event.preventDefault(); search(); };
    find.oninput = () => {
        feedback.hidden = true;
        if (!find.value || downstream.has(find.value)) search();
    };
    const zoom = factor => network.moveTo({ scale: network.getScale() * factor });
    document.querySelector("#plus").onclick = () => zoom(1.25);
    document.querySelector("#minus").onclick = () => zoom(.8);
    document.querySelector("#fit").onclick = () => selected ? select(null) : fit();
    function updateSettings(name) {
        if (name === "labels") return network.redraw();
        if (!name || name === "arrows") {
            network.setOptions({ edges: { arrows: { to: { enabled: controls.arrows.checked, scaleFactor: .55 } } } });
        }
        if (name !== "arrows") network.setOptions({ physics: { barnesHut: forces() } });
    }
    settings.oninput = event => updateSettings(event.target.name);
    settings.onreset = () => requestAnimationFrame(() => updateSettings());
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
    const cols = Math.round(Math.sqrt(components.length * (wide ? 1.5 : .6)));
    const rows = Math.ceil(components.length / cols);
    const spacing = 220 * Math.sqrt(Math.max(...components.map(group => group.length)));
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
