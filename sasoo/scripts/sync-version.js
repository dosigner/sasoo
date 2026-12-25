#!/usr/bin/env node
/**
 * Sync version from root VERSION file to package.json files, Python backend,
 * OpenAPI snapshots, and Rust crate manifest/lockfile.
 *
 * Usage: node scripts/sync-version.js
 */

const fs = require('fs');
const path = require('path');

const ROOT = path.resolve(__dirname, '..');
const VERSION_FILE = path.join(ROOT, 'VERSION');

// Read version
const version = fs.readFileSync(VERSION_FILE, 'utf-8').trim();
if (!/^\d+\.\d+\.\d+/.test(version)) {
  console.error(`Invalid version in VERSION file: "${version}"`);
  process.exit(1);
}

console.log(`Syncing version: ${version}`);

let updated = 0;

function writeIfChanged(filePath, oldContent, newContent, label) {
  if (newContent !== oldContent) {
    fs.writeFileSync(filePath, newContent, 'utf-8');
    console.log(`  ${label}: updated to ${version}`);
    updated++;
  } else {
    console.log(`  ${label}: already ${version}`);
  }
}

// 1. package.json files
const packageJsonFiles = [
  path.join(ROOT, 'package.json'),
  path.join(ROOT, 'frontend', 'package.json'),
];

for (const filePath of packageJsonFiles) {
  const label = path.relative(ROOT, filePath);
  if (!fs.existsSync(filePath)) {
    console.warn(`  SKIP ${label} (not found)`);
    continue;
  }

  const pkg = JSON.parse(fs.readFileSync(filePath, 'utf-8'));
  if (pkg.version !== version) {
    const old = pkg.version;
    pkg.version = version;
    fs.writeFileSync(filePath, JSON.stringify(pkg, null, 2) + '\n', 'utf-8');
    console.log(`  ${label}: ${old} -> ${version}`);
    updated++;
  } else {
    console.log(`  ${label}: already ${version}`);
  }
}

// 2. backend/main.py version strings
const mainPy = path.join(ROOT, 'backend', 'main.py');
if (fs.existsSync(mainPy)) {
  const content = fs.readFileSync(mainPy, 'utf-8');
  const newContent = content
    .replace(/version="[\d.]+"/g, `version="${version}"`)
    .replace(/("version":\s*)"[\d.]+"/g, `$1"${version}"`);
  writeIfChanged(mainPy, content, newContent, 'backend/main.py');
}

// 3. OpenAPI snapshots (preserve exact formatting, validate parsed info.version)
const openApiFiles = [
  path.join(ROOT, 'backend', 'api', 'fixtures', 'openapi_snapshot.json'),
  path.join(ROOT, 'backend-rust', 'resources', 'openapi-wire.json'),
];

for (const filePath of openApiFiles) {
  const label = path.relative(ROOT, filePath);
  if (!fs.existsSync(filePath)) {
    console.warn(`  SKIP ${label} (not found)`);
    continue;
  }
  const content = fs.readFileSync(filePath, 'utf-8');
  const parsed = JSON.parse(content);
  const current = parsed?.info?.version;
  if (typeof current !== 'string') {
    console.error(`Missing info.version in ${label}`);
    process.exit(1);
  }
  const newContent = content.replace(
    /("info"\s*:\s*\{[^{}]*?"version"\s*:\s*)"[^"]+"/,
    `$1"${version}"`,
  );
  const reparsed = JSON.parse(newContent);
  if (reparsed?.info?.version !== version) {
    console.error(`Failed to update info.version in ${label}`);
    process.exit(1);
  }
  writeIfChanged(filePath, content, newContent, label);
}

// 4. Rust Cargo.toml ([package] version)
const cargoToml = path.join(ROOT, 'backend-rust', 'Cargo.toml');
if (fs.existsSync(cargoToml)) {
  const content = fs.readFileSync(cargoToml, 'utf-8');
  const newContent = content.replace(
    /(\[package\][\s\S]*?^version\s*=\s*)"[^"]+"/m,
    `$1"${version}"`,
  );
  if (!new RegExp(`\\[package\\][\\s\\S]*?^version\\s*=\\s*"${version.replace(/\./g, '\\.')}"`, 'm').test(newContent)) {
    console.error('Failed to update [package] version in backend-rust/Cargo.toml');
    process.exit(1);
  }
  writeIfChanged(cargoToml, content, newContent, 'backend-rust/Cargo.toml');
}

// 5. Rust Cargo.lock (sasoo-backend package entry)
const cargoLock = path.join(ROOT, 'backend-rust', 'Cargo.lock');
if (fs.existsSync(cargoLock)) {
  const content = fs.readFileSync(cargoLock, 'utf-8');
  const pattern = /(\[\[package\]\]\r?\nname = "sasoo-backend"\r?\nversion = )"[^"]+"/;
  if (!pattern.test(content)) {
    console.error('Could not locate sasoo-backend package entry in backend-rust/Cargo.lock');
    process.exit(1);
  }
  const newContent = content.replace(pattern, `$1"${version}"`);
  writeIfChanged(cargoLock, content, newContent, 'backend-rust/Cargo.lock');
}

console.log(`\nDone. ${updated} file(s) updated.`);
