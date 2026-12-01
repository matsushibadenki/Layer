// Bake the same rounded cap for every control. Nine-slice painting preserves the
// bevel at any button width without allocating a WebGL context in each window.
import { Color, DirectionalLight, ExtrudeGeometry, Mesh, MeshStandardMaterial, Raycaster, Shape, Vector3 } from 'three';
import { PNG } from 'pngjs';
import { writeFileSync } from 'node:fs';

const shape = new Shape();
const half = 14, radius = 3;
shape.moveTo(-half + radius, -half);
for (let corner = 0; corner < 4; corner++) {
  const angle = (corner - 1) * Math.PI / 2;
  const x = corner < 2 ? half - radius : -half + radius;
  const y = corner === 0 || corner === 3 ? -half + radius : half - radius;
  shape.absarc(x, y, radius, angle, angle + Math.PI / 2, false);
}
shape.closePath();
const geometry = new ExtrudeGeometry(shape, {
  depth: 1, bevelEnabled: true, bevelThickness: 0.9, bevelSize: 0.8, bevelSegments: 5, curveSegments: 5
});
const key = new DirectionalLight(0xffffff);
key.position.set(-0.28, 0.55, 0.8).normalize();
const eye = new Vector3(0, 0, 1);
const halfway = key.position.clone().add(eye).normalize();
const ray = new Raycaster();
ray.ray.direction.set(0, 0, -1);
const width = 96;

for (const [theme, neutral, selected] of [['light', 0xe9ebee, 0xd2deeb], ['dark', 0x363a40, 0x455568]]) {
  for (const pressed of [false, true]) {
    const material = new MeshStandardMaterial({ color: pressed ? selected : neutral, metalness: 0.16, roughness: 0.48 });
    const mesh = new Mesh(geometry, material);
    mesh.updateMatrixWorld();
    const image = new PNG({ width, height: width });
    for (let y = 0; y < width; y++) {
      for (let x = 0; x < width; x++) {
        const offset = (y * width + x) * 4;
        ray.ray.origin.set((x + 0.5) / 3 - 16, 16 - (y + 0.5) / 3, 40);
        const [hit] = ray.intersectObject(mesh);
        if (!hit) continue;
        const normal = hit.normal.clone().normalize();
        if (pressed) { normal.x *= -1; normal.y *= -1; }
        const diffuse = Math.max(0, normal.dot(key.position));
        const specular = Math.pow(Math.max(0, normal.dot(halfway)), 2 / material.roughness ** 2);
        const tint = material.color.clone().multiplyScalar(0.65 + 0.36 * diffuse + hit.point.y * 0.0018);
        tint.addScalar(specular * material.metalness * (theme === 'light' ? 0.38 : 0.12));
        const rgb = new Color().copy(tint).convertLinearToSRGB();
        image.data[offset] = Math.min(255, Math.round(rgb.r * 255));
        image.data[offset + 1] = Math.min(255, Math.round(rgb.g * 255));
        image.data[offset + 2] = Math.min(255, Math.round(rgb.b * 255));
        image.data[offset + 3] = 255;
      }
    }
    const state = pressed ? 'pressed' : 'raised';
    writeFileSync(new URL('../../ui/materials/' + theme + '-' + state + '.png', import.meta.url), PNG.sync.write(image));
    material.dispose();
  }
}
geometry.dispose();
