// Bake a recessed channel around two coplanar surfaces. Only the channel has
// opacity, so a normal, hovered or selected button always shows its host color.
import { DirectionalLight, Vector2, Vector3 } from 'three';
import { PNG } from 'pngjs';
import { writeFileSync } from 'node:fs';

const scale = 4;
const size = 32;
const halfExtent = 14.8;
const radius = 4;
const halfWidth = 0.72;
const light = new DirectionalLight(0xffffff);
light.position.set(-0.65, 0.8, 0.9).normalize();
// Grazing facets catch the upper-left light. A narrow specular lobe over a
// broader satin lobe gives a polished edge without lifting the button face.
const halfway = light.position.clone().add(new Vector3(0, 0, 1)).normalize();
const flatReflection = halfway.z ** 36;
const shoulderWidth = 1.65;
const normal = new Vector3();
const corner = new Vector2();

for (const [theme, highlight, shadow] of [['light', 0.99, 0.57], ['dark', 0.70, 0.86]]) {
  for (const active of [false, true]) {
    const depth = active ? 0.44 : 0.31;
    const image = new PNG({ width: size * scale, height: size * scale });
    for (let y = 0; y < image.height; y++) {
      for (let x = 0; x < image.width; x++) {
        const px = (x + 0.5) / scale - size / 2;
        const py = size / 2 - (y + 0.5) / scale;
        const dx = Math.abs(px) - (halfExtent - radius);
        const dy = Math.abs(py) - (halfExtent - radius);
        corner.set(Math.max(0, dx), Math.max(0, dy));
        const distance = corner.length() + Math.min(Math.max(dx, dy), 0) - radius;
        if (distance >= halfWidth || distance <= -halfWidth - shoulderWidth) continue;
        corner.normalize();
        const nx = corner.x * Math.sign(px);
        const ny = corner.y * Math.sign(py);
        const inside = Math.max(0, -distance - halfWidth);
        const facing = nx * light.position.x + ny * light.position.y;

        // Distance increases outwards. Both shoulders of the cosine profile
        // return to z=0 with zero slope; the center of the groove is at -depth.
        const angle = Math.PI * Math.max(-1, distance / halfWidth);
        const slope = depth * Math.PI / (2 * halfWidth) * Math.sin(angle);
        normal.set(-slope * nx, -slope * ny, 1).normalize();
        const occlusion = 0.16 * (1 + Math.cos(angle)) / 2;
        const specular = Math.max(0, normal.dot(halfway)) ** 36 - flatReflection;
        const satin = distance < -halfWidth ? facing * 0.19 * (1 - inside / shoulderWidth) ** 2 : 0;
        const intensity = normal.dot(light.position) - light.position.z - occlusion + 0.84 * specular + satin;
        const offset = (y * image.width + x) * 4;
        // A cool neutral shadow keeps the reflection readable on white surfaces.
        image.data[offset] = intensity > 0 ? 255 : 9;
        image.data[offset + 1] = intensity > 0 ? 255 : 15;
        image.data[offset + 2] = intensity > 0 ? 255 : 24;
        image.data[offset + 3] = Math.round(255 * Math.min(1, Math.abs(intensity) * (intensity > 0 ? highlight : shadow)));
      }
    }
    const name = theme + '-groove' + (active ? '-active' : '') + '.png';
    writeFileSync(new URL('../../ui/materials/' + name, import.meta.url), PNG.sync.write(image));
  }
}
