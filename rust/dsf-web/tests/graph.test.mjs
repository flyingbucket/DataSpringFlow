// Run with node --test rust/dsf-web/tests/graph.test.mjs (Node 22.7+).
import test from "node:test";
import assert from "node:assert/strict";
import { drawOverlay } from "../assets/graph-overlay.js";

// Record canvas commands in screen coordinates without loading a browser or vis-network.
function render({ density = 75, scale = .75, active, spacing = 170 } = {}) {
    const points = [
        { id: "hub@v1", label: "hub", links: ["source@v1", "result@v1"], upstream: ["source@v1"] },
        { id: "source@v1", label: "source", links: ["hub@v1"], upstream: [] },
        { id: "result@v1", label: "result", links: ["hub@v1"], upstream: ["hub@v1"] },
        { id: "other@v1", label: "other", links: [], upstream: [] },
    ];
    const positions = {};
    points.forEach((point, i) => {
        point.size = 12;
        positions[point.id] = { x: 400 + [0, -1, 1, 2][i] * spacing, y: 250 };
    });
    const network = { getScale: () => scale, getPositions: () => positions, canvasToDOM: p => p };
    const labels = [], directions = [];
    const ctx = {
        canvas: { clientWidth: 800, clientHeight: 500 },
        getTransform: () => ({ a: 2 * scale }),
        setTransform: ratio => assert.equal(ratio, 2),
        measureText: text => ({ width: text.length * 7 }),
        fillText: (text, x, y) => labels.push({ text, x, y }),
        rotate: angle => directions.push(angle),
        save() {}, restore() {}, fillRect() {}, strokeText() {}, translate() {},
        beginPath() {}, moveTo() {}, lineTo() {}, arc() {}, fill() {}, stroke() {},
    };
    drawOverlay(ctx, network, points, {}, active, density);
    return { labels, directions };
}

test("show versions on zoom and prioritize connected nodes as density decreases", () => {
    assert.deepEqual(render().labels.map(l => l.text), ["hub", "source", "result", "other"]);
    assert.equal(render({ scale: 1.4 }).labels[0].text, "hub@v1");
    assert.deepEqual(render({ density: 15 }).labels.map(l => l.text), ["hub"]);
    assert.deepEqual(render({ density: 0 }).labels, []);
});

test("focus shows direct neighbors even with labels off and preserves edge direction", () => {
    const { labels, directions } = render({ active: "hub@v1", density: 0 });
    assert.deepEqual(labels.map(l => l.text), ["hub@v1", "source", "result"]);
    // The source is left of the hub, the result is right. Both arrows point right.
    assert.deepEqual(directions, [0, 0]);
});

test("crowded nodes share the available label space without overlapping", () => {
    const { labels } = render({ spacing: 10 });
    assert.ok(labels.length >= 2);
    for (const [i, a] of labels.entries()) {
        for (const b of labels.slice(i + 1)) {
            assert.ok(Math.abs(a.x - b.x) >= (a.text.length + b.text.length) * 3.5 || Math.abs(a.y - b.y) >= 18);
        }
    }
});
