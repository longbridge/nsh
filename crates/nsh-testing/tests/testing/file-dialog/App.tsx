import { readFile, writeFile } from "fs/promises";
import { mount, signal, Text, View } from "nsh";
import { FileDialog, moveToTrash, openPath, revealPath, Window } from "nsh/desktop";
import process from "process";

function Press(props: { label: string; onPress: () => void }) {
  return (
    <View onPress={props.onPress}>
      <Text>{props.label}</Text>
    </View>
  );
}

function App() {
  const dataDir = process.dataDir ?? null;
  const folder = signal("folder: idle");
  const folders = signal("folders: idle");
  const file = signal("file: idle");
  const files = signal("files: idle");
  const save = signal("save: idle");
  const opened = signal("open: idle");
  const reveal = signal("reveal: idle");
  const trash = signal("trash: idle");
  const lastFolder = signal<string | null>(null);
  const lastSaved = signal<string | null>(null);

  return (
    <View style={{ flex: 1 }}>
      <Text testID="data-dir">{dataDir ?? ""}</Text>
      <Text>{folder()}</Text>
      <Text>{folders()}</Text>
      <Text>{file()}</Text>
      <Text>{files()}</Text>
      <Text>{save()}</Text>
      <Text>{opened()}</Text>
      <Text>{reveal()}</Text>
      <Text>{trash()}</Text>
      <Press
        label="Open Folder"
        onPress={async () => {
          try {
            const picked = await FileDialog.openFolder({
              title: "Choose Workspace",
              buttonLabel: "Open",
            });
            lastFolder.set(picked);
            folder.set(picked === null ? "folder: cancelled" : `folder: ${picked}`);
          } catch (e) {
            folder.set(`folder: error ${(e as Error).message}`);
          }
        }}
      />
      <Press
        label="Open Folders"
        onPress={async () => {
          try {
            const picked = await FileDialog.openFolders({
              title: "Choose Workspaces",
            });
            folders.set(picked.length === 0 ? "folders: cancelled" : `folders: ${picked.join(",")}`);
          } catch (e) {
            folders.set(`folders: error ${(e as Error).message}`);
          }
        }}
      />
      <Press
        label="Open File"
        onPress={async () => {
          try {
            const picked = await FileDialog.openFile({
              title: "Choose File",
              buttonLabel: "Pick",
              directory: dataDir ?? undefined,
            });
            file.set(picked === null ? "file: cancelled" : `file: ${picked}`);
          } catch (e) {
            file.set(`file: error ${(e as Error).message}`);
          }
        }}
      />
      <Press
        label="Open Files"
        onPress={async () => {
          try {
            const picked = await FileDialog.openFiles({
              title: "Choose Docs",
              directory: dataDir ?? undefined,
              filters: [{ name: "Markdown", extensions: [".MD", "*.markdown"] }],
            });
            files.set(picked.length === 0 ? "files: cancelled" : `files: ${picked.join(",")}`);
          } catch (e) {
            files.set(`files: error ${(e as Error).message}`);
          }
        }}
      />
      <Press
        label="Save File"
        onPress={async () => {
          try {
            const chosen = await FileDialog.saveFile({
              title: "Export Report",
              buttonLabel: "Export",
              fileName: "Report.md",
              directory: dataDir ?? undefined,
              filters: [{ name: "Markdown", extensions: ["md"] }],
            });
            lastSaved.set(chosen);
            save.set(chosen === null ? "save: cancelled" : `save: ${chosen}`);
          } catch (e) {
            save.set(`save: error ${(e as Error).message}`);
          }
        }}
      />
      <Press
        label="Open Path"
        onPress={async () => {
          const target = lastFolder();
          if (!target) {
            opened.set("open: none");
            return;
          }
          try {
            await openPath(target);
            opened.set("open: ok");
          } catch (e) {
            opened.set(`open: error ${(e as Error).message}`);
          }
        }}
      />
      <Press
        label="Reveal Folder"
        onPress={async () => {
          const target = lastFolder();
          if (!target) {
            reveal.set("reveal: none");
            return;
          }
          try {
            await revealPath(target);
            reveal.set("reveal: ok");
          } catch (e) {
            reveal.set(`reveal: error ${(e as Error).message}`);
          }
        }}
      />
      <Press
        label="Write And Trash"
        onPress={async () => {
          const target = lastSaved();
          if (!target) {
            trash.set("trash: none");
            return;
          }
          try {
            await writeFile(target, "keep");
            const moved = await moveToTrash(target);
            const kept = await readFile(target, "utf8");
            trash.set(`trash: ${String(moved)} ${kept}`);
          } catch (e) {
            trash.set(`trash: error ${(e as Error).message}`);
          }
        }}
      />
    </View>
  );
}

mount(() => <Window id="main">{App}</Window>);
