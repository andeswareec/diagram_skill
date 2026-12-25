const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");

test("npm package exposes projmap MCP executable", () => {
  const root = path.resolve(__dirname, "..");
  const pkg = JSON.parse(fs.readFileSync(path.join(root, "package.json"), "utf8"));
  assert.equal(pkg.name, "projmap-mcp");
  assert.equal(pkg.bin["projmap-mcp"], "bin/projmap.js");
  assert.equal(pkg.bin.projmap, "bin/projmap.js");
  assert.equal(fs.existsSync(path.join(root, pkg.bin["projmap-mcp"])), true);
});

test("agent MCP configuration uses npx package", () => {
  const root = path.resolve(__dirname, "..");
  const claude = JSON.parse(fs.readFileSync(path.join(root, ".mcp.json"), "utf8"));
  assert.equal(claude.mcpServers.projmap.command, "npx");
  assert.deepEqual(claude.mcpServers.projmap.args, [
    "-y",
    "projmap-mcp",
    "--mcp",
  ]);
});
