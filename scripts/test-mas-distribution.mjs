import { spawn } from "node:child_process";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const ROOT = fileURLToPath(new URL("..", import.meta.url));
const APP_URL = pathToFileURL(path.join(ROOT, "desktop", "app", "index.html")).href;
const CHROME = [
  process.env.CHROME_PATH,
  "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
  "/Applications/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing"
].filter(Boolean).find((candidate) => fs.existsSync(candidate));

assert.ok(CHROME, "Google Chrome was not found; set CHROME_PATH to its executable.");

const profile = fs.mkdtempSync(path.join(os.tmpdir(), "lifeos-mas-distribution-"));
const chrome = spawn(CHROME, [
  "--headless=new",
  "--disable-gpu",
  "--disable-background-networking",
  "--disable-extensions",
  "--no-first-run",
  "--remote-allow-origins=*",
  "--remote-debugging-port=0",
  `--user-data-dir=${profile}`,
  "about:blank"
], { stdio: "ignore" });
const exitPromise = new Promise((resolve) => chrome.once("exit", resolve));

function delay(milliseconds) {
  return new Promise((resolve) => setTimeout(resolve, milliseconds));
}

async function waitForValue(read, description) {
  const deadline = Date.now() + 10000;
  while (Date.now() < deadline) {
    const value = await read();
    if (value) return value;
    await delay(50);
  }
  throw new Error(`Timed out waiting for ${description}`);
}

let socket;
try {
  const port = await waitForValue(() => {
    const activePort = path.join(profile, "DevToolsActivePort");
    return fs.existsSync(activePort) ? fs.readFileSync(activePort, "utf8").split("\n")[0].trim() : "";
  }, "Chrome DevTools port");
  const targets = await waitForValue(async () => {
    const response = await fetch(`http://127.0.0.1:${port}/json/list`);
    const pages = await response.json();
    return pages.find((target) => target.type === "page");
  }, "Chrome page target");

  socket = new WebSocket(targets.webSocketDebuggerUrl);
  await new Promise((resolve, reject) => {
    socket.addEventListener("open", resolve, { once: true });
    socket.addEventListener("error", reject, { once: true });
  });

  let nextId = 0;
  const pending = new Map();
  socket.addEventListener("message", (event) => {
    const message = JSON.parse(event.data);
    if (!message.id) return;
    const request = pending.get(message.id);
    if (!request) return;
    pending.delete(message.id);
    if (message.error) request.reject(new Error(message.error.message));
    else request.resolve(message.result || {});
  });

  function send(method, params = {}) {
    return new Promise((resolve, reject) => {
      const id = ++nextId;
      pending.set(id, { resolve, reject });
      socket.send(JSON.stringify({ id, method, params }));
    });
  }

  async function evaluate(expression) {
    const response = await send("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true, userGesture: true });
    if (response.exceptionDetails) throw new Error(response.exceptionDetails.exception?.description || response.exceptionDetails.text);
    return response.result?.value;
  }

  await send("Page.enable");
  await send("Runtime.enable");

  await send("Page.navigate", { url: APP_URL });
  await waitForValue(
    () => evaluate(`location.href === ${JSON.stringify(APP_URL)} && document.readyState === "complete"`),
    "standard page to load"
  );
  assert.equal(
    await evaluate(`Boolean(document.getElementById("supportAuthorButton"))`),
    true,
    "非 MAS 环境应保留支持作者入口"
  );

  const masStub = `window.__TAURI__ = {
    core: {
      invoke(command) {
        if (command === "get_app_distribution") return Promise.resolve("mas");
        return Promise.reject(new Error("MAS test stub: " + command));
      }
    }
  };`;
  await send("Page.addScriptToEvaluateOnNewDocument", { source: masStub });
  await send("Page.navigate", { url: APP_URL });
  await waitForValue(
    () => evaluate(`location.href === ${JSON.stringify(APP_URL)} && document.readyState === "complete"`),
    "MAS page to load"
  );
  await waitForValue(
    () => evaluate(`document.getElementById("supportAuthorButton") === null && document.getElementById("donationOverlay") === null`),
    "MAS build to remove donation entry and dialog"
  );

  console.log("PASS MAS build removes donation entry; standard build keeps it");
} finally {
  if (socket?.readyState === WebSocket.OPEN) {
    socket.send(JSON.stringify({ id: -1, method: "Browser.close" }));
  } else if (chrome.exitCode === null && chrome.signalCode === null) {
    chrome.kill("SIGTERM");
  }
  if (chrome.exitCode === null && chrome.signalCode === null) {
    const exited = await Promise.race([exitPromise.then(() => true), delay(5000).then(() => false)]);
    if (!exited) {
      chrome.kill("SIGKILL");
      await exitPromise;
    }
  }
  if (socket?.readyState === WebSocket.OPEN) socket.close();
  fs.rmSync(profile, { recursive: true, force: true, maxRetries: 20, retryDelay: 100 });
}
