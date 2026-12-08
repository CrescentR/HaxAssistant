#!/usr/bin/env node
// Run the Tauri shell on this machine (Windows) against a Vite dev server on another
// machine (the Mac running `npm run dev:lan`), so frontend edits hot-reload here.
//
//   npm run tauri:remote -- 192.168.0.100
//   $env:HAX_DEV_HOST = "192.168.0.100"; npm run tauri:remote      (PowerShell)
//
// Only the frontend is remote. Rust changes still need this command restarted, and the
// Rust side, data/ and OCR run from this machine's checkout.
import { spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { createRequire } from "node:module";
import process from "node:process";

const PORT = 1420;
const host = (process.argv[2] || process.env.HAX_DEV_HOST || "").trim();
if (!host || host.startsWith("-")) {
  console.error("用法：npm run tauri:remote -- <Mac 的局域网 IP>，例如 npm run tauri:remote -- 192.168.0.100");
  process.exit(2);
}
if (!/^[A-Za-z0-9.-]+$/.test(host)) {
  console.error(`不是有效的主机名或 IP：${host}`);
  process.exit(2);
}

const devUrl = `http://${host}:${PORT}`;
try {
  const res = await fetch(devUrl, { signal: AbortSignal.timeout(4000) });
  if (!res.ok) throw new Error(`HTTP ${res.status}`);
} catch (err) {
  console.error(`连不上 ${devUrl}（${err.message}）。请检查：`);
  console.error("  1. Mac 上已在 apps/desktop 运行 npm run dev:lan");
  console.error("  2. 两台电脑在同一局域网，IP 正确（Mac 上运行 ipconfig getifaddr en0 查看）");
  console.error("  3. macOS 防火墙允许 node 接受传入连接");
  process.exit(1);
}

const require = createRequire(import.meta.url);
const cli = require.resolve("@tauri-apps/cli/tauri.js");
if (!existsSync(cli)) {
  console.error("找不到 @tauri-apps/cli，请先在 apps/desktop 运行 npm install");
  process.exit(1);
}

// Merged over tauri.conf.json for this run only; beforeDevCommand is cleared so no
// second Vite starts here.
const override = JSON.stringify({ build: { devUrl, beforeDevCommand: "" } });
console.log(`使用 Mac 上的前端：${devUrl}`);
const child = spawn(process.execPath, [cli, "dev", "--config", override, ...process.argv.slice(3)], {
  stdio: "inherit",
});
child.on("exit", (code, signal) => process.exit(signal ? 1 : code ?? 0));
