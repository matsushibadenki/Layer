// The two supplied folder drawings share one symbol sheet across all file views.
const artwork = `
    <linearGradient id="closed-face" x1="45" y1="43" x2="179" y2="223" gradientUnits="userSpaceOnUse">
      <stop stop-color="#91B9CF"/><stop offset=".43" stop-color="#729DB6"/><stop offset="1" stop-color="#395F7C"/>
    </linearGradient>
    <linearGradient id="closed-edge" x1="86" y1="40" x2="170" y2="213" gradientUnits="userSpaceOnUse">
      <stop stop-color="#D1E4EC"/><stop offset=".48" stop-color="#86AFC4"/><stop offset="1" stop-color="#2E506B"/>
    </linearGradient>
    <linearGradient id="closed-thickness" x1="128" y1="70" x2="128" y2="216" gradientUnits="userSpaceOnUse">
      <stop stop-color="#557D96"/><stop offset="1" stop-color="#294960"/>
    </linearGradient>
    <linearGradient id="closed-crease" x1="40" y1="0" x2="216" y2="0" gradientUnits="userSpaceOnUse">
      <stop stop-color="#CDE5EF" stop-opacity="0"/><stop offset=".2" stop-color="#CDE5EF" stop-opacity=".32"/><stop offset=".8" stop-color="#CDE5EF" stop-opacity=".12"/><stop offset="1" stop-color="#CDE5EF" stop-opacity="0"/>
    </linearGradient>
  
    <g id="closed-shadow">
      <path d="M49 215H207" stroke="#183248" stroke-opacity=".035" stroke-width="20" stroke-linecap="round"/>
      <path d="M49 214H207" stroke="#183248" stroke-opacity=".055" stroke-width="12" stroke-linecap="round"/>
      <path d="M49 213H207" stroke="#183248" stroke-opacity=".09" stroke-width="6" stroke-linecap="round"/>
    </g>
    <g id="closed-back">
      <path d="M24 63C24 50.85 33.85 41 46 41H85C92 41 98.1 43.8 103 49L116 62C119.8 65.8 124.5 68 130 68H211C222.6 68 232 77.4 232 89V193C232 205.15 222.15 215 210 215H46C33.85 215 24 205.15 24 193Z" fill="url(#closed-thickness)"/>
      <path d="M24 62C24 49.85 33.85 40 46 40H85C92 40 98.1 42.8 103 48L116 61C119.8 64.8 124.5 67 130 67H211C222.6 67 232 76.4 232 88V189C232 201.15 222.15 211 210 211H46C33.85 211 24 201.15 24 189Z" fill="url(#closed-face)" stroke="url(#closed-edge)" stroke-width="1.5"/>
      <path d="M40 63V61C40 56.6 43.6 53 48 53H84C88.7 53 92.4 54.8 96 58.5L108 71" stroke="#E3F2F7" stroke-opacity=".29" stroke-width="1.6" stroke-linecap="round"/>
      <path d="M44 199C46.5 202 50 203.5 55 203.5H201C206 203.5 209.5 202 212 199" stroke="url(#closed-crease)" stroke-width="1.4" stroke-linecap="round"/>
    </g>
    <linearGradient id="filled-back-gradient" x1="44" y1="42" x2="185" y2="181" gradientUnits="userSpaceOnUse">
      <stop stop-color="#91B9CF"/><stop offset=".48" stop-color="#648DA8"/><stop offset="1" stop-color="#385D79"/>
    </linearGradient>
    <linearGradient id="filled-rim" x1="110" y1="56" x2="110" y2="195" gradientUnits="userSpaceOnUse">
      <stop stop-color="#D1E4EC"/><stop offset="1" stop-color="#385B73"/>
    </linearGradient>
    <linearGradient id="filled-paper-gradient" x1="127" y1="76" x2="127" y2="123" gradientUnits="userSpaceOnUse">
      <stop stop-color="#F1F5F4"/><stop offset="1" stop-color="#A8BEC8"/>
    </linearGradient>
    <linearGradient id="filled-front-gradient" x1="75" y1="94" x2="152" y2="218" gradientUnits="userSpaceOnUse">
      <stop stop-color="#83B1C8"/><stop offset=".42" stop-color="#638EA9"/><stop offset="1" stop-color="#395F7C"/>
    </linearGradient>
    <linearGradient id="filled-frontRim" x1="128" y1="92" x2="128" y2="214" gradientUnits="userSpaceOnUse">
      <stop stop-color="#B8D8E6"/><stop offset=".44" stop-color="#6E98B0"/><stop offset="1" stop-color="#2E506B"/>
    </linearGradient>
    <linearGradient id="filled-crease" x1="43" y1="0" x2="212" y2="0" gradientUnits="userSpaceOnUse">
      <stop stop-color="#C0DCE8" stop-opacity="0"/><stop offset=".32" stop-color="#C0DCE8" stop-opacity=".53"/><stop offset="1" stop-color="#C0DCE8" stop-opacity="0"/>
    </linearGradient>
  
    <g id="filled-shadow">
      <path d="M49 214H205" stroke="#183248" stroke-opacity=".035" stroke-width="20" stroke-linecap="round"/>
      <path d="M49 213H205" stroke="#183248" stroke-opacity=".055" stroke-width="12" stroke-linecap="round"/>
      <path d="M49 212H205" stroke="#183248" stroke-opacity=".09" stroke-width="6" stroke-linecap="round"/>
    </g>
    <g id="filled-back">
      <path d="M24 62C24 49.85 33.85 40 46 40H85C92 40 98.1 42.8 103 48L116 61C119.8 64.8 124.5 67 130 67H211C222.6 67 232 76.4 232 88V190C232 202.15 222.15 212 210 212H46C33.85 212 24 202.15 24 190Z" fill="url(#filled-back-gradient)" stroke="url(#filled-rim)" stroke-width="1.5"/>
      <path d="M40 63V61C40 56.6 43.6 53 48 53H84C88.7 53 92.4 54.8 96 58.5L108 71" stroke="#E3F2F7" stroke-opacity=".29" stroke-width="1.6" stroke-linecap="round"/>
    </g>
    <g id="filled-paper">
      <path d="M40 93V88C40 81.4 45.4 76 52 76H204C210.6 76 216 81.4 216 88V115H40Z" fill="url(#filled-paper-gradient)"/>
      <path d="M53 77H203" stroke="white" stroke-opacity=".75" stroke-width="1.3" stroke-linecap="round"/>
    </g>
    <g id="filled-front">
      <path d="M40 94H216C229 94 237 103.9 235.4 116.5L224.8 193.2C223.2 205 214.8 212 203 212H53C41.2 212 32.8 205 31.2 193.2L20.6 116.5C19 103.9 27 94 40 94Z" fill="url(#filled-front-gradient)" stroke="url(#filled-frontRim)" stroke-width="1.6" stroke-linejoin="round"/>
      <path d="M39 104H217" stroke="url(#filled-crease)" stroke-width="1.3" stroke-linecap="round"/>
      <path d="M44 200C46.5 203 50 204.5 55 204.5H201C206 204.5 209.5 203 212 200" stroke="#C9E2EC" stroke-opacity=".11" stroke-width="1.4" stroke-linecap="round"/>
    </g>
`;

const labelInks = {
  red: [197, 85, 84], orange: [203, 133, 67], yellow: [190, 161, 67],
  green: [87, 147, 104], blue: [74, 134, 200], purple: [149, 104, 180], gray: [130, 134, 140]
};
export const colorLabels = Object.keys(labelInks);

function inkFilter(color, rgb) {
  const channels = rgb.map((value, index) => {
    const mid = value / 255;
    const shades = [mid * .18, mid, mid + (1 - mid) * .88].join(' ');
    return '<feFunc' + 'RGB'[index] + ' type="table" tableValues="' + shades + '"/>';
  }).join('');
  return '<filter id="layer-ink-' + color + '" color-interpolation-filters="sRGB">' +
    '<feColorMatrix type="saturate" values="0"/><feComponentTransfer>' + channels + '</feComponentTransfer></filter>';
}

const filters = Object.entries(labelInks).map(([color, rgb]) => inkFilter(color, rgb)).join('');
document.body.insertAdjacentHTML('afterbegin', '<svg class="folder-definitions" aria-hidden="true" width="0" height="0" xmlns="http://www.w3.org/2000/svg"><defs>' + artwork + filters + '</defs></svg>');

export function folderIcon(item = {}, tile = false) {
  const state = item.has_contents ? 'filled' : 'closed';
  const color = colorLabels.includes(item.color_label) ? item.color_label : 'none';
  const tint = color === 'none' ? '' : ' filter="url(#layer-ink-' + color + ')"';
  const layer = (part, ink = '') => '<use href="#' + state + '-' + part + '"' + ink + '/>';
  const top = tile ? (item.has_contents ? -20 : -18) : 0;
  return '<svg class="folder-icon" aria-hidden="true" data-shape="' + state + '" data-ink="' + color +
    '" viewBox="0 ' + top + ' 256 256" fill="none">' + layer('shadow') + layer('back', tint) +
    (item.has_contents ? layer('paper') + layer('front', tint) : '') + '</svg>';
}
