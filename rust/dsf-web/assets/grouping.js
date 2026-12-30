const list = document.querySelector("#view-list");
const detail = document.querySelector("#view-detail");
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
async function get(url) {
    const response = await fetch(url);
    if (!response.ok) throw Error(await response.text());
    return response.json();
}
function load(view, parts, members = false) {
    const q = new URLSearchParams({name:view.name, global:view.source==="global", depth: members ? 0 : 1, members});
    if (parts.length) q.set("at",parts.map(x=>x.replaceAll("~","~0").replaceAll("/","~1")).join("/"));
    return get("/api/view?" + q);
}
function stats(group) {
    const status = el("span",null,"distribution");
    for (const [key, n] of Object.entries(group.statuses)) {
        const item = el("span",n,key);
        item.title = key.replace("_"," ");
        status.append(item);
    }
    const oldest = el("span", date(group.oldest_verified_at) + (group.never_verified ? " *" : ""));
    const size = el("span",bytes(group.total_bytes));
    size.title = group.total_bytes.toLocaleString() + " bytes";
    return [el("b",group.dataset_count),el("span",group.file_count),size,status,oldest,el("span",date(group.latest_created_at))];
}
function memberList(ids,view) {
    const links = el("div",null,"member-list");
    for (const id of ids) {
        const link = el("a",id);
        link.href = "/workspace?" + new URLSearchParams(view.scope==="global" ? {id,global:true} : {id});
        links.append(link);
    }
    return links;
}
function appendGroups(parent, view, parts, group) {
    for (const [key, child] of Object.entries(group.groups)) {
        const path = [...parts,key];
        const branch = el("details");
        const row = el("summary",null,"group-line");
        const label = el("span",key || "(empty)","group-key");
        label.style.paddingLeft = (parts.length * 14) + "px";
        label.title = view.group_by[parts.length] + " · " + key;
        row.append(label,...stats(child));
        const body = el("div");
        branch.append(row,body);
        parent.append(branch);
        branch.ontoggle = async () => {
            if (!branch.open || body.childNodes.length) return;
            body.textContent = "Loading…";
            const leaf = path.length === view.group_by.length;
            try {
                const sub = await load(view,path,leaf);
                body.replaceChildren();
                if (leaf) body.append(memberList(sub.members,view));
                else appendGroups(body,view,path,sub);
            } catch (error) {
                body.textContent = error.message;
                branch.addEventListener("toggle",()=>body.replaceChildren(),{once:true});
            }
        };
    }
}
async function render(view) {
    detail.replaceChildren(el("h2",view.name));
    if (view.description) detail.append(el("p",view.description));
    detail.append(el("code",view.group_by.join("  /  ")));
    detail.append(el("p",[view.source+" view",view.scope+" datasets",view.owner].join(" · ")));
    const table = el("div",null,"group-table");
    detail.append(table);
    const head = el("div",null,"group-line group-head");
    for (const label of ["Group","Datasets","Files","Size","Verification","Oldest check","Latest entry"]) head.append(el("span",label));
    const root = await load(view,[]);
    const total = el("div",null,"group-line group-total");
    total.append(el("b","All matches"),...stats(root));
    table.append(head,total);
    appendGroups(table,view,[],root);
    if (!root.dataset_count) detail.append(el("p","No datasets match this view."));
    const legend = el("div",null,"group-legend");
    for (const key of Object.keys(root.statuses)) legend.append(el("span",key.replace("_"," "),key));
    legend.append(el("span","* Includes unverified datasets · UTC"));
    detail.append(legend);
}
async function init() {
    const views = await get("/api/views");
    if (!views.length) {
        detail.replaceChildren(el("h2","No saved views"), el("p","Create a view from the CLI, then refresh this page."),el("code","dsf view create by-owner --group-by owner"));
        return;
    }
    const q = new URLSearchParams(location.search);
    const selected = views.find(v=>v.name===q.get("name") && v.source===q.get("source")) || views[0];
    for (const view of views) {
        const link = el("a",view.name);
        link.append(el("small",view.source));
        link.href = "/views?" + new URLSearchParams({name:view.name,source:view.source});
        if (view === selected) link.setAttribute("aria-current","page");
        list.append(link);
    }
    await render(selected);
}
init().catch(error => {detail.textContent = error.message;});
