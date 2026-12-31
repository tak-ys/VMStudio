const { test } = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");

function read(version, file) {
  return JSON.parse(fs.readFileSync(path.join(__dirname, version, file), "utf8"));
}

for (const version of ["1.18.0", "1.35.4", "1.37.7"]) {
  test(version + " list and status agree for our running VM", () => {
    const [row] = read(version, "ls-running.json");
    const status = read(version, "status-running.json");
    for (const key of ["name", "state", "cpus", "memory_mib"]) {
      assert.equal(row[key], status[key]);
    }
    assert.equal(status.state, "running");
    assert.equal(status.cpus, 1);
    assert.equal(status.memory_mib, 512);
    assert.equal(read(version, "status-created.json").state, "created");
    assert.match(row.name, /^vmstudio-/);
  });

  test(version + " missing VM uses stderr and a nonzero exit", () => {
    const { code, stdout, stderr } = read(version, "missing.json");
    assert.equal(code, 1);
    assert.equal(stdout, "");
    if (version === "1.37.7") {
      assert.equal(JSON.parse(stderr).error.code, "NOT_FOUND");
    } else {
      assert.match(stderr, /not found/);
    }
  });
}

test("post-stop and unreachable observations", () => {
  assert.equal(read("1.18.0", "status-stopped.json").state, "stopped");
  assert.equal(read("1.35.4", "status-stopped.json").state, "stopped");
  assert.equal(read("1.37.7", "status-after-interrupt.json").state, "stopped");
  assert.equal(read("1.37.7", "status-before-unreachable.json").state, "running");
  assert.equal(read("1.37.7", "ls-unreachable.json")[0].state, "unreachable");
});

test("1.35.4 reports guest usage with explicit units", () => {
  const stats = read("1.35.4", "stats-running.json");
  assert.equal(stats.name, read("1.35.4", "status-running.json").name);
  assert.ok(Number.isFinite(stats.cpu_percent) && stats.cpu_percent >= 0);
  const { used_bytes, total_bytes } = stats.memory;
  assert.ok(Number.isSafeInteger(used_bytes) && used_bytes >= 0);
  assert.ok(Number.isSafeInteger(total_bytes) && total_bytes > 0 && used_bytes <= total_bytes);
});

test("1.46.5 network fields agree across inventory and status", () => {
  const samples = read("1.46.5", "network.json");
  const npm = "=registry.npmjs.org";
  const restricted = { network: true, credentials: [], block_private: [] };
  const off = { network: false, credentials: [] };
  const expected = {
    unrestricted: ["running", { network: true, credentials: [] }],
    exact: ["created", { ...restricted, allowed_hosts: [npm] }],
    suffix: ["created", { ...restricted, allowed_hosts: ["python.org"] }],
    two: ["stopped", { ...restricted, allowed_hosts: [npm, "=pypi.org"] }],
    off: ["stopped", off],
    offRestart: ["running", off],
    privateAfterRemoval: ["running", restricted],
  };
  for (const [tag, [state, policy]] of Object.entries(expected)) {
    const { ls, status } = samples[tag];
    assert.deepEqual(ls, [status], tag);
    assert.match(status.name, /^vmstudio-/);
    assert.deepEqual(status, { name: status.name, state, cpus: 1, memory_mib: 256, ...policy }, tag);
  }
});
