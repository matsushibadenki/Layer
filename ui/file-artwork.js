// Adapted from the file categories and document artwork in FTP-client.
const extensions = {
  image: 'jpg jpeg png apng gif webp avif svg svgz heic heif tif tiff bmp ico raw psd ai',
  video: 'mp4 mov m4v avi mkv webm ogv mpg mpeg wmv',
  audio: 'mp3 wav aac flac ogg oga opus m4a aiff wma',
  archive: 'zip tar gz tgz bz2 xz 7z rar dmg pkg iso',
  code: 'html htm css scss sass less js jsx mjs cjs ts tsx php py rb rs go java kt c cc cpp h hpp swift sh bash zsh vue svelte sql',
  data: 'json json5 yaml yml toml xml plist env ini conf config lock',
  spreadsheet: 'csv tsv xls xlsx xlsm numbers ods',
  document: 'txt md markdown rtf doc docx pages odt epub',
  pdf: 'pdf'
};
const categories = new Map(Object.entries(extensions).flatMap(([category, types]) =>
  types.split(' ').map(extension => [extension, category])));
const codeNames = new Set(['makefile', 'dockerfile', 'gemfile', 'rakefile', 'cmakelists.txt']);
const media = new Set(['image', 'video', 'audio']);

const symbols = {
  image: '<rect x="19" y="19" width="26" height="20" rx="3"/><path d="m20 37 7-8 6 5 4-4 7 7"/><circle cx="37" cy="25" r="1.5" fill="currentColor" stroke="none"/>',
  video: '<rect x="19" y="19" width="26" height="20" rx="3"/><path d="m29 24 9 5-9 5Z" fill="currentColor" stroke="none"/>',
  audio: '<path d="M29 33V20l10-2v13"/><ellipse cx="26" cy="34" rx="3" ry="2.5" fill="currentColor"/><ellipse cx="36" cy="32" rx="3" ry="2.5" fill="currentColor"/>',
  archive: '<path d="M31 16h3m-5 4h3m-1 4h3m-5 4h3"/><rect x="29" y="32" width="6" height="7" rx="1.5"/>',
  code: '<path d="m26 23-7 6 7 6m12-12 7 6-7 6m-4-14-4 16"/>',
  data: '<path d="M26 21c-4 0-4 2-4 5 0 2-1 3-3 3 2 0 3 1 3 3 0 3 0 5 4 5m12-16c4 0 4 2 4 5 0 2 1 3 3 3-2 0-3 1-3 3 0 3 0 5-4 5"/>',
  spreadsheet: '<rect x="20" y="20" width="24" height="17" rx="2"/><path d="M20 26h24m-24 5h24m-16-11v17m8-17v17"/>',
  document: '<path d="M22 22h20M22 29h20M22 36h12"/>'
};

export function fileArtwork(item) {
  const name = item.name.toLowerCase();
  const dot = name.lastIndexOf('.');
  const extension = dot > 0 ? name.slice(dot + 1) : '';
  const category = item.viewer_kind === 'project' ? 'image' : media.has(item.viewer_kind) ? item.viewer_kind :
    codeNames.has(name) ? 'code' :
    /^(readme|license|changelog|authors)(\..*)?$/.test(name) ? 'document' :
    categories.get(extension) ?? 'generic';
  const badge = /^[a-z0-9]{1,5}$/.test(extension) ? extension.toUpperCase() : '';
  return '<svg class="tile-file" data-format="' + category + '" aria-hidden="true" viewBox="0 0 64 64">' +
    '<path d="M15 4h24l13 13v40a3 3 0 0 1-3 3H15a3 3 0 0 1-3-3V7a3 3 0 0 1 3-3Z" fill="var(--tile-paper)" stroke="var(--tile-paper-edge)" stroke-width="1.25"/>' +
    '<path d="M39 4v10a3 3 0 0 0 3 3h10" fill="var(--tile-fold)" stroke="var(--tile-paper-edge)" stroke-width="1.25"/>' +
    '<g class="tile-file-mark" fill="none" stroke="currentColor" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round">' +
      (symbols[category] ?? symbols.document) + '</g>' +
    (badge ? '<rect class="tile-file-band" x="5" y="43" width="54" height="16" rx="4"/>' +
      '<text x="32" y="55" text-anchor="middle" font-size="13" font-weight="700" fill="white">' + badge + '</text>' : '') +
    '</svg>';
}
