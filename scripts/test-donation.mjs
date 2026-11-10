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

const profile = fs.mkdtempSync(path.join(os.tmpdir(), "lifeos-donation-"));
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
  await send("Emulation.setDeviceMetricsOverride", { width: 1440, height: 1000, deviceScaleFactor: 1, mobile: false });
  await send("Page.navigate", { url: APP_URL });
  await waitForValue(
    () => evaluate(`location.href === ${JSON.stringify(APP_URL)} && document.readyState === "complete" && Boolean(document.getElementById("settingsButton"))`),
    "journal page to load"
  );

  await evaluate(`document.getElementById("settingsButton").click()`);
  assert.equal(await evaluate(`Boolean(document.getElementById("supportAuthorButton"))`), true, "设置中应显示支持作者入口");

  await evaluate(`document.getElementById("supportAuthorButton").click()`);
  assert.equal(await evaluate(`document.getElementById("donationOverlay").hidden`), false, "点击支持作者应打开捐赠弹窗");
  assert.equal(await evaluate(`document.getElementById("donationOverlay").getAttribute("role")`), "dialog");
  await waitForValue(
    () => evaluate(`(() => { const image = document.getElementById("wechatRewardQr"); return image?.complete && image.naturalWidth > 0; })()`),
    "WeChat reward image to load"
  );
  const desktopScreenshot = await send("Page.captureScreenshot", { format: "png" });
  fs.writeFileSync("/tmp/lifeos-donation-desktop.png", Buffer.from(desktopScreenshot.data, "base64"));

  await evaluate(`document.getElementById("donationClose").click()`);
  assert.equal(await evaluate(`document.getElementById("donationOverlay").hidden`), true, "关闭按钮应隐藏捐赠弹窗");
  assert.equal(await evaluate(`document.getElementById("settingsOverlay").hidden`), false, "关闭捐赠弹窗后应保留设置弹窗");

  await send("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 1, mobile: false });
  await evaluate(`document.getElementById("supportAuthorButton").click()`);
  assert.equal(await evaluate(`(() => {
    const dialog = document.querySelector(".donation-dialog").getBoundingClientRect();
    const image = document.getElementById("wechatRewardQr").getBoundingClientRect();
    return dialog.left >= 0 && dialog.right <= innerWidth && image.left >= dialog.left && image.right <= dialog.right;
  })()`), true, "窄屏下捐赠弹窗和赞赏码不应横向溢出");
  assert.equal(await evaluate(`(() => {
    const range = document.createRange();
    range.selectNodeContents(document.getElementById("donationClose"));
    return range.getClientRects().length;
  })()`), 1, "窄屏下关闭按钮文案不应换行");
  const mobileScreenshot = await send("Page.captureScreenshot", { format: "png" });
  fs.writeFileSync("/tmp/lifeos-donation-mobile.png", Buffer.from(mobileScreenshot.data, "base64"));

  await evaluate(`document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }))`);
  assert.equal(await evaluate(`document.getElementById("donationOverlay").hidden`), true, "Escape 应关闭捐赠弹窗");
  assert.equal(await evaluate(`document.getElementById("settingsOverlay").hidden`), false, "Escape 关闭捐赠弹窗后应保留设置弹窗");

  console.log("PASS donation entry opens a local QR dialog and returns to settings");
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
