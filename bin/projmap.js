#!/usr/bin/env node

const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { spawnSync } = require("node:child_process");

const executableName = process.platform === "win32" ? "projmap.exe" : "projmap";

function candidatePaths() {
  const cargoHome = process.env.CARGO_HOME
    ? path.resolve(process.env.CARGO_HOME)
    : path.join(os.homedir(), ".cargo");
  const candidates = [path.join(cargoHome, "bin", executableName)];

  if (process.env.PATH) {
    for (const directory of process.env.PATH.split(path.delimiter)) {
      candidates.push(path.join(directory, executableName));
    }
  }
  return candidates;
}

function findExecutable() {
  for (const candidate of candidatePaths()) {
    if (candidate && fs.existsSync(candidate)) {
      return candidate;
    }
  }
  return null;
}

function installWithCargo() {
  const cargo = process.platform === "win32" ? "cargo.exe" : "cargo";
  const probe = spawnSync(cargo, ["--version"], { stdio: "ignore" });
  if (probe.error) {
    console.error("projmap requires Rust/Cargo for the first run.");
    console.error("Install Rust from https://rustup.rs/ and retry.");
    process.exit(1);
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
  if (result.status !== 0) {
    process.exit(result.status || 1);
  }
  return findExecutable();
}

const executable = findExecutable() || installWithCargo();
if (!executable) {
  console.error("projmap was installed but could not be located.");
  process.exit(1);
}

const result = spawnSync(executable, process.argv.slice(2), {
  stdio: "inherit",
  env: process.env,
});
process.exit(result.status ?? 1);
