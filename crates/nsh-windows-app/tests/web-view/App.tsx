// Packaged by CI (`.github/workflows/windows.yml`): an app that shows a web
// view gets `WebView2Loader.dll` next to the prebuilt runner.
import { mount, WebView } from "nsh";

mount(() => <WebView class="flex-1" html="<p>Hello from a web view</p>" />);
