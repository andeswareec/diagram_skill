#!/usr/bin/env node

const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { spawnSync } = require("node:child_process");

const executableName = process.platform === "win32" ? "projmap.exe" : "projmap";
const cargoHome = process.env.CARGO_HOME
  ? path.resolve(process.env.CARGO_HOME)
  : path.join(os.homedir(), ".cargo");
const binary = path.join(cargoHome, "bin", executableName);

if (fs.existsSync(binary)) {
  process.exit(0);
}

const cargo = process.platform === "win32" ? "cargo.exe" : "cargo";
const probe = spawnSync(cargo, ["--version"], { stdio: "ignore" });
if (probe.error) {
  console.warn("Rust/Cargo was not found. projmap will install it on first use.");
  process.exit(0);
}

const result = spawnSync(
  cargo,
  [
    "install",
    "--git",
    "https://github.com/andeswareec/diagram_skill.git",
    "--locked",
    "projmap",
  ],
  { stdio: "inherit" },
);
process.exit(result.status || 0);
