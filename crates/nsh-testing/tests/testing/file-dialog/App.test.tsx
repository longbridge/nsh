import { expect, open, test } from "nsh/test";
import { fileURLToPath } from "url";

const fixtureDir = fileURLToPath(new URL(".", import.meta.url)).replace(/[\\/]+$/, "");
const fileA = fileURLToPath(new URL("./App.tsx", import.meta.url));
const fileB = fileURLToPath(new URL("./nsh.json", import.meta.url));
const norm = (value: string | null) => value?.replace(/\\/g, "/") ?? null;

test("onOpenDialog, onSaveDialog and fileRequests stub and record FileDialog calls", async () => {
  const app = await open("./App.tsx", { platform: "macos" });
  const dataDir = app.texts("id:data-dir")[0];
  expect(dataDir.length).toBeGreaterThan(0);
  const sep = dataDir.includes("\\") ? "\\" : "/";
  const saveTarget = `${dataDir.replace(/[\\/]+$/, "")}${sep}Report.md`;

  // Before stubbing, file dialogs are unavailable on the headless platform.
  await app.press("Open Folder");
  await app.waitFor("text:/^folder: error /");
  expect(app.fileRequests()).toEqual([]);

  await app.onOpenDialog([]);
  await app.press("Open Folder");
  await app.waitFor("text:folder: cancelled");

  await app.onOpenDialog([fixtureDir]);
  await app.press("Open Folder");
  await app.waitFor(`text:folder: ${fixtureDir}`);

  await app.press("Open Path");
  await app.waitFor("text:open: ok");

  await app.press("Reveal Folder");
  await app.waitFor("text:reveal: ok");

  await app.onOpenDialog([fileA, fileB]);
  await app.press("Open File");
  await app.waitFor(`text:file: ${fileA}`);

  // Sticky preset: a second call still receives the same paths.
  await app.press("Open Files");
  await app.waitFor(`text:files: ${fileA},${fileB}`);

  await app.onOpenDialog([fixtureDir, dataDir]);
  await app.press("Open Folders");
  await app.waitFor(`text:folders: ${fixtureDir},${dataDir}`);

  await app.onSaveDialog();
  await app.press("Save File");
  await app.waitFor("text:save: cancelled");

  await app.onSaveDialog(saveTarget);
  await app.press("Save File");
  await app.waitFor(`text:save: ${saveTarget}`);

  await app.press("Write And Trash");
  await app.waitFor("text:trash: null keep");

  const requests = app.fileRequests();
  expect(requests).toHaveLength(10);
  expect(requests.map((r) => ({ ...r, path: r.path === null ? null : "<path>" }))).toEqual([
    {
      kind: "openFolder",
      title: "Choose Workspace",
      buttonLabel: "Open",
      directory: null,
      fileName: null,
      filters: [],
      path: null,
    },
    {
      kind: "openFolder",
      title: "Choose Workspace",
      buttonLabel: "Open",
      directory: null,
      fileName: null,
      filters: [],
      path: null,
    },
    {
      kind: "openPath",
      title: null,
      buttonLabel: null,
      directory: null,
      fileName: null,
      filters: [],
      path: "<path>",
    },
    {
      kind: "revealPath",
      title: null,
      buttonLabel: null,
      directory: null,
      fileName: null,
      filters: [],
      path: "<path>",
    },
    {
      kind: "openFile",
      title: "Choose File",
      buttonLabel: "Pick",
      directory: dataDir,
      fileName: null,
      filters: [],
      path: null,
    },
    {
      kind: "openFiles",
      title: "Choose Docs",
      buttonLabel: null,
      directory: dataDir,
      fileName: null,
      filters: [{ name: "Markdown", extensions: ["md", "markdown"] }],
      path: null,
    },
    {
      kind: "openFolders",
      title: "Choose Workspaces",
      buttonLabel: null,
      directory: null,
      fileName: null,
      filters: [],
      path: null,
    },
    {
      kind: "saveFile",
      title: "Export Report",
      buttonLabel: "Export",
      directory: dataDir,
      fileName: "Report.md",
      filters: [{ name: "Markdown", extensions: ["md"] }],
      path: null,
    },
    {
      kind: "saveFile",
      title: "Export Report",
      buttonLabel: "Export",
      directory: dataDir,
      fileName: "Report.md",
      filters: [{ name: "Markdown", extensions: ["md"] }],
      path: null,
    },
    {
      kind: "moveToTrash",
      title: null,
      buttonLabel: null,
      directory: null,
      fileName: null,
      filters: [],
      path: "<path>",
    },
  ]);

  expect(norm(requests[2].path)?.endsWith("/tests/testing/file-dialog")).toBe(true);
  expect(norm(requests[3].path)?.endsWith("/tests/testing/file-dialog")).toBe(true);
  expect(norm(requests[9].path)?.endsWith("/Report.md")).toBe(true);
});

test("onSaveDialog alone enables file requests so open dialogs cancel", async () => {
  const app = await open("./App.tsx", { platform: "macos" });

  await app.onSaveDialog(null);
  await app.press("Open Folder");
  await app.waitFor("text:folder: cancelled");

  expect(app.fileRequests()).toEqual([
    {
      kind: "openFolder",
      title: "Choose Workspace",
      buttonLabel: "Open",
      directory: null,
      fileName: null,
      filters: [],
      path: null,
    },
  ]);
});
