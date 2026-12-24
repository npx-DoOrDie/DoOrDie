#!/usr/bin/env node
"use strict";

const { spawn } = require("node:child_process");
const { existsSync } = require("node:fs");
const { join } = require("node:path");

const name = `${process.platform}-${process.arch}`;
const file = process.platform === "win32" ? "doordie.exe" : "doordie";
const binary = join(__dirname, name, file);

if (!existsSync(binary)) {
  console.error(`doordie: no binary for ${name}; try "cargo install doordie"`);
  process.exit(1);
}

const child = spawn(binary, process.argv.slice(2), { stdio: "inherit" });
// The terminal sends Ctrl+C to the child as well; stay until it has saved its state.
process.on("SIGINT", () => {});
for (const signal of ["SIGTERM", "SIGHUP"]) {
  process.on(signal, () => child.kill(signal));
}
child.on("error", (error) => {
  console.error(`doordie: ${error.message}`);
  process.exit(1);
});
child.on("exit", (code, signal) => {
  process.exit(signal ? 1 : code);
});
