// electron-builder afterPack hook (rebuildup/hoxay#1145): keep each
// platform output dir out of the Spotlight index so packaged .app
// bundles never surface as launch candidates next to the managed app.
// The marker is also committed at release/ for checkouts that never
// rebuild; this hook re-creates it if the output dir was wiped.
const { writeFileSync } = require("node:fs");
const { join } = require("node:path");

module.exports = async function afterPack(context) {
  writeFileSync(join(context.appOutDir, ".metadata_never_index"), "");
};
