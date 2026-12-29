// Plays an exported web game in Chromium without a window. Started by `web.rs` with Playwright's
// folder and the settings as JSON. Prints what the page reports, one line each:
//   LOG <text>, ERROR <text>, NOTE <text>, SHOT <file>, DONE or FAIL <text>
import { createRequire } from "node:module";
import { join } from "node:path";

const [folder, json] = process.argv.slice(2);
const settings = JSON.parse(json);
const { chromium } = createRequire(join(folder, "x.js"))("playwright-core");
const say = (kind, text) => console.log(`${kind} ${String(text).replaceAll(/\s*\n\s*/g, " | ")}`);
const wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

let browser;
try {
  browser = await chromium.launch({
    // The complete browser: the smaller one for tests has no graphics device.
    channel: "chromium",
    args: [
      "--enable-unsafe-webgpu",
      "--enable-features=Vulkan",
      "--autoplay-policy=no-user-gesture-required",
      ...(settings.fast_gpu ? ["--force_high_performance_gpu"] : []),
    ],
  });
  const [width, height] = settings.size;
  const context = await browser.newContext({ viewport: { width, height } });
  const page = await context.newPage();
  let finished;
  const done = new Promise((resolve) => { finished = resolve; });
  page.on("console", (message) => {
    const text = message.text();
    // Browsers only warn about shaders that they refuse.
    const isError = message.type() === "error" || /^(Error while parsing|\[Invalid)/.test(text);
    say(isError ? "ERROR" : "LOG", text);
    if (text.includes('"summary"')) finished();
  });
  page.on("pageerror", (error) => { say("ERROR", error.message); });
  page.on("crash", () => { say("ERROR", "the page crashed"); finished(); });
  page.on("requestfailed", (request) => {
    say("ERROR", `${request.url()}: ${request.failure()?.errorText}`);
  });
  if (settings.slowdown > 1) {
    const session = await context.newCDPSession(page);
    await session.send("Emulation.setCPUThrottlingRate", { rate: settings.slowdown });
  }
  await page.goto(settings.url);
  // The game shows a message if it cannot run.
  const problem = page.locator("#problem:visible").waitFor({ timeout: 0 })
    .then(async () => { say("ERROR", await page.locator("#problem").textContent()); finished(); })
    .catch(() => {});
  // The game plays by itself during a test. These events check that a real player's input
  // arrives without errors.
  const play = (async () => {
    const canvas = page.locator("#game");
    for (let turn = 0; ; turn++) {
      await wait(500);
      await page.mouse.move(width * (0.4 + 0.2 * (turn % 2)), height / 2);
      if (turn % 4 === 0) await canvas.click({ timeout: 2000 });
      await page.keyboard.press(["w", "a", "s", "d", "Space"][turn % 5], { delay: 100 });
    }
  })().catch(() => {});
  await done;
  // Not earlier, because a screenshot holds up the game. Its last frame stays on the page.
  await page.screenshot({ path: settings.screenshot, timeout: 15000 });
  say("SHOT", settings.screenshot);
  const gpu = await page.evaluate(async () => {
    const adapter = await navigator.gpu?.requestAdapter({ powerPreference: "high-performance" });
    return adapter && `${adapter.info.vendor} ${adapter.info.architecture}`;
  }).catch(() => null);
  if (gpu) say("NOTE", `Graphics card: ${gpu}`);
  say("DONE", "");
} catch (error) {
  say("FAIL", error.message);
  process.exitCode = 1;
} finally {
  await browser?.close().catch(() => {});
}
process.exit();
