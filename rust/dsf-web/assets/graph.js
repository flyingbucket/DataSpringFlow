import { edge, options, palette } from "./network.js";

const container = document.querySelector("#network");
if (container) mount(JSON.parse(container.dataset.datasets));

function mount(datasets) {
    const records = new Map(datasets.map(d => [d.id, d]));
    const downstream = new Map(datasets.map(d => [d.id, []]));
    const edges = [];
    for (const dataset of datasets) {
        for (const dep of dataset.dependencies) {
            if (!downstream.has(dep)) downstream.set(dep, []);
            downstream.get(dep).push(dataset.id);
            edges.push(edge(dep, dataset.id));
        }
    }
    document.querySelector("#missing").hidden = downstream.size === records.size;
    const ids = [...downstream.keys()];
    const datalist = document.querySelector("#nodes");
    for (const id of ids) datalist.append(new Option(id, id));

    function styleNodes(colors) {
        return ids.map(id => {
            const record = records.get(id);
            const accent = !record ? colors.broken : record.dependencies.length ? colors.derived : colors.root;
            const normal = { background: accent, border: colors.surface };
            const active = { background: accent, border: colors.text };
            return {
                id, label: id, shape: "dot", size: 13 + Math.min(12, downstream.get(id).length * 2),
                borderWidth: 2, borderWidthSelected: 4,
                color: { ...normal, highlight: active, hover: active },
                font: { strokeWidth: 5, strokeColor: colors.surface },
            };
        });
    }
    const colors = palette();
    const nodes = new vis.DataSet(styleNodes(colors));
    const network = new vis.Network(container, { nodes, edges }, {
        ...options(colors),
        layout: { randomSeed: 13, improvedLayout: false },
        physics: {
            solver: "barnesHut",
            barnesHut: { gravitationalConstant: -5800, springLength: 165, springConstant: .045, avoidOverlap: .5 },
            stabilization: { iterations: 350 },
        },
    });
    document.addEventListener("themechange", () => {
        const colors = palette();
        nodes.update(styleNodes(colors));
        network.setOptions(options(colors));
    });

    const feedback = document.querySelector("#feedback");
    const initial = feedback.textContent;
    const selected = document.querySelector("#selected");
    const neighbors = document.querySelector("#neighbors");
    const inspect = document.querySelector("#inspect");
    const find = document.querySelector("#find");

    function showLinks(title, items) {
        const heading = document.createElement("h3");
        heading.textContent = title + " (" + items.length + ")";
        neighbors.append(heading);
        for (const id of items) {
            const link = document.createElement("button");
            link.className = "related";
            link.textContent = id;
            link.onclick = () => select(id, true);
            neighbors.append(link);
        }
    }
    function select(id, focus = false) {
        const url = new URL(location.href);
        if (id) url.searchParams.set("id", id);
        else url.searchParams.delete("id");
        history.replaceState(null, "", url);
        selected.hidden = !id;
        feedback.textContent = id ? "" : initial;
        if (!id) {
            network.unselectAll();
            return;
        }
        network.selectNodes([id]);
        if (focus) network.focus(id, { scale: 1.05, animation: { duration: 300 } });
        const record = records.get(id);
        selected.querySelector("h3").textContent = id;
        document.querySelector("#attributes").textContent = record ?
            [record.owner, record.scope, record.status].join(" · ") : "Not found in this registry";
        inspect.hidden = !record;
        inspect.href = "/workspace?id=" + encodeURIComponent(id);
        neighbors.replaceChildren();
        if (record) showLinks("Upstream", record.dependencies);
        showLinks("Downstream", downstream.get(id));
    }
    network.on("click", event => select(event.nodes[0]));
    const initialId = new URL(location.href).searchParams.get("id");
    if (initialId && downstream.has(initialId)) select(initialId);
    else if (initialId) feedback.textContent = "Dataset not found in this registry.";

    function search() {
        const term = find.value.trim().toLowerCase();
        if (!term) return select(null);
        const match = downstream.has(find.value) ? find.value : ids.find(id => id.toLowerCase().includes(term));
        if (match) select(match, true);
        else {
            select(null);
            feedback.textContent = "No matching dataset. Try another name or tag.";
        }
    }
    find.form.onsubmit = event => { event.preventDefault(); search(); };
    find.oninput = () => { if (!find.value || downstream.has(find.value)) search(); };
    const zoom = factor => network.moveTo({ scale: network.getScale() * factor });
    document.querySelector("#plus").onclick = () => zoom(1.25);
    document.querySelector("#minus").onclick = () => zoom(.8);
    function fit() {
        network.fit();
        // Leave room for labels on narrow screens.
        if (container.clientWidth < 520) zoom(.85);
    }
    network.once("stabilized", fit);
    document.querySelector("#fit").onclick = fit;
}
