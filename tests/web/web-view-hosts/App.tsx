// The web check of the hosts a web view may show (`crates/nsh-platform-web/web/web-view-hosts-browser.test.mjs`):
// `nsh.json` lists `listed.test` only. Each web view starts there, or with the app's own HTML; the test's server answers
// for both hosts and says what the pages of `listed.test` do next.
import { mount, View, WebView } from "nsh";

const pages = ["page", "redirect", "location", "link", "nested", "blob"];
const html = [
  `<a href="http://other.test/from-html">Other site</a><img src="http://listed.test/shown-by-html">
   <script>document.querySelector("a").click()</script>`,
  `<iframe src="http://listed.test/framed-by-html"></iframe>`,
  `<iframe src="http://other.test/framed-by-html"></iframe>`,
];

mount(() => (
  <View style={{ flex: 1 }}>
    {pages.map((page) => <WebView src={`http://listed.test/${page}`} style={{ height: 60 }} />)}
    {html.map((page) => <WebView html={page} style={{ height: 60 }} />)}
  </View>
));
