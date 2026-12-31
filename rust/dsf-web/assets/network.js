// Both graphs use the same visual direction: input → derived dataset.
export const edge = (from, to) => ({ from, to, arrows: { to: { enabled: true, scaleFactor: .7 } } });

export function palette() {
    const style = getComputedStyle(document.documentElement);
    const color = name => style.getPropertyValue("--" + name).trim();
    return {
        bg: color("bg"), muted: color("muted"), text: color("text"), surface: color("surface"), line: color("subtle"),
        healthy: color("mint"), broken: color("red"), broken_deps: color("amber"),
        busy: color("teal"), unverified: color("muted"),
        root: color("lime"), derived: color("teal"), group: color("mint"), outside: color("muted"),
    };
}

export function options(colors) {
    return {
        nodes: { font: { face: "Arial, sans-serif", color: colors.text, size: 15 } },
        edges: {
            color: { color: colors.line, highlight: colors.healthy, hover: colors.healthy, inherit: false },
            width: 1.4, smooth: false,
        },
        interaction: { hover: true, selectConnectedEdges: true },
    };
}
