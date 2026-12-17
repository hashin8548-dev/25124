import fs from "node:fs";

const [inputPath, outputPath] = process.argv.slice(2);
if (!inputPath || !outputPath) {
  throw new Error("usage: node compare_voxel_source_image_hashes.mjs <input.json> <output.json>");
}

const report = JSON.parse(fs.readFileSync(inputPath, "utf8").replace(/^\uFEFF/, ""));
const images = report.images ?? [];

function gcd(a, b) {
  while (b !== 0) [a, b] = [b, a % b];
  return a;
}
function aspectKey(image) {
  const divisor = gcd(image.decoded_width, image.decoded_height);
  return String(image.decoded_width / divisor) + ":" + String(image.decoded_height / divisor);
}
function hamming(left, right) {
  if (typeof left !== "string" || typeof right !== "string" || left.length !== 64 || right.length !== 64) {
    throw new Error("invalid 64-bit dHash");
  }
  let distance = 0;
  for (let index = 0; index < 64; index++) if (left[index] !== right[index]) distance++;
  return distance;
}
function mapRole(image) {
  const filename = image.archive_path.split("/").at(-1).toLowerCase().replace(/\.png$/, "");
  if (/(?:_n|_normal)$/.test(filename)) return "normal";
  if (/(?:_s|_specular)$/.test(filename)) return "specular";
  if (/(?:_e|_emissive)$/.test(filename)) return "emissive";
  if (/(?:_h|_height)$/.test(filename)) return "height";
  if (/(?:_ao|_occlusion)$/.test(filename)) return "ambient_occlusion";
  if (/(?:_r|_roughness)$/.test(filename)) return "roughness";
  if (/(?:_m|_metallic)$/.test(filename)) return "metallic";
  return "albedo_or_unclassified";
}function meanAbsoluteError(leftBase64, rightBase64) {
  const left = Buffer.from(leftBase64 ?? "", "base64");
  const right = Buffer.from(rightBase64 ?? "", "base64");
  if (left.length === 0 || left.length !== right.length) return Number.POSITIVE_INFINITY;
  let total = 0;
  for (let index = 0; index < left.length; index++) total += Math.abs(left[index] - right[index]);
  return total / left.length;
}

const groups = new Map();
for (const image of images) {
  if (image.decode_status !== "decoded" || !image.perceptual_dhash64) continue;
  const key = image.category + "|" + mapRole(image) + "|" + image.decoded_width + "x" + image.decoded_height;
  const group = groups.get(key) ?? [];
  group.push(image);
  groups.set(key, group);
}

const candidates = [];
for (const group of groups.values()) {
  for (let left = 0; left < group.length; left++) {
    for (let right = left + 1; right < group.length; right++) {
      const a = group[left];
      const b = group[right];
      if (a.decoded_pixel_hash_bgra8 === b.decoded_pixel_hash_bgra8) continue;
      const distance = hamming(a.perceptual_dhash64, b.perceptual_dhash64);
      if (distance > 2) continue;
      const rgbMae = meanAbsoluteError(a.perceptual_sample_rgb32_base64, b.perceptual_sample_rgb32_base64);
      const alphaMae = meanAbsoluteError(a.perceptual_sample_alpha32_base64, b.perceptual_sample_alpha32_base64);
      if (rgbMae > 3 || alphaMae > 3) continue;
      candidates.push({
        path_a: a.archive_path,
        path_b: b.archive_path,
        category_a: a.category,
        category_b: b.category,
        map_role: mapRole(a),
        dimensions_a: String(a.decoded_width) + "x" + String(a.decoded_height),
        dimensions_b: String(b.decoded_width) + "x" + String(b.decoded_height),
        dhash_hamming_distance: distance,
        rgb_mean_absolute_error_32x32: Number(rgbMae.toFixed(2)),
        alpha_mean_absolute_error_32x32: Number(alphaMae.toFixed(2)),
        exact_decoded_pixel_match: false,
        manual_review_required: true,
      });
    }
  }
}

candidates.sort((a, b) =>
  a.dhash_hamming_distance - b.dhash_hamming_distance ||
  a.rgb_mean_absolute_error_32x32 - b.rgb_mean_absolute_error_32x32 ||
  a.path_a.localeCompare(b.path_a) ||
  a.path_b.localeCompare(b.path_b)
);

report.decoder.near_duplicate_threshold = {
  method: "64-bit dHash plus 9x8 RGB/alpha sample mean absolute error",
  max_hamming_distance: 2,
  max_rgb_mean_absolute_error_32x32: 3,
  max_alpha_mean_absolute_error_32x32: 3,
  grouping: "same texture category and same category and exact dimensions",
  exact_pixel_duplicates_excluded: true,
  result_semantics: "candidate pairs only; never treated as interchangeable without manual source/model review",
};
report.near_duplicate_candidates = candidates;
report.summary.near_duplicate_candidates = candidates.length;
report.summary.near_duplicate_candidate_pairs = candidates.length;

fs.writeFileSync(outputPath, JSON.stringify(report, null, 2) + "\n", "utf8");
process.stdout.write(JSON.stringify({
  decoded_images: images.length,
  exact_duplicate_groups: report.decoded_pixel_duplicate_groups?.length ?? 0,
  near_duplicate_candidates: candidates.length,
}, null, 2) + "\n");

