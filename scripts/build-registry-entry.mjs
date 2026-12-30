import fs from 'node:fs';
import { compactServiceFields, hasManagedServiceOperations } from './detect-version-releases.mjs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const OFFICIAL_PLUGIN_RAW_BASE_URL =
  'https://raw.githubusercontent.com/taichuy/1flowbase-official-plugins/main';

function readField(content, fieldName, fallback = '') {
  if (content.trimStart().startsWith('{')) {
    return String(JSON.parse(content)[fieldName] ?? fallback);
  }
  const escapedField = fieldName.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  const match = content.match(new RegExp(`^${escapedField}:\\s*(.+)$`, 'm'));
  return match ? match[1].trim() : fallback;
}

function nullableField(content, fieldName) {
  const value = readField(content, fieldName, '');
  return value || null;
}

function readListField(content, fieldName) {
  // Slot cardinality is part of routing, so do not collapse duplicates before validation.
  const project = fieldName === 'slot_codes' ? values => values.map(value => value.trim()).filter(Boolean) : normalizeList;
  if (content.trimStart().startsWith('{')) {
    return project(JSON.parse(content)[fieldName] ?? []);
  }
  const escapedField = fieldName.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  const lines = content.split(/\r?\n/);
  const fieldPattern = new RegExp(`^${escapedField}:\\s*(.*)$`);
  const fieldIndex = lines.findIndex((line) => fieldPattern.test(line));
  if (fieldIndex < 0) return [];
  const inline = lines[fieldIndex].match(fieldPattern)?.[1]?.trim();
  if (inline) {
    if (!inline.startsWith('[') || !inline.endsWith(']')) {
      throw new Error(`${fieldName} must be a YAML list`);
    }
    return project(inline.slice(1, -1).split(','));
  }
  const values = [];
  for (let index = fieldIndex + 1; index < lines.length; index += 1) {
    const match = lines[index].match(/^\s{2}-\s+(.+?)\s*$/);
    if (!match) break;
    values.push(match[1]);
  }
  return project(values);
}

// Display metadata only. The host verifies the packaged manifest for authorization.
export function contributionPermissions(content) {
  const inline = content.match(/^managed:[ \t]*(\{.*\})[ \t]*$/m);
  if (inline || content.trimStart().startsWith('{')) {
    const doc = inline ? { managed: JSON.parse(inline[1]), ...compactServiceFields(content) } : JSON.parse(content);
    const grants = (doc.managed?.module?.contributions ?? []).flatMap(item => item.required_permissions ?? []);
    if (doc.permission_profiles) {
      for (const op of doc.managed_service?.operations ?? []) {
        const profile = doc.permission_profiles[op.permission_profile];
        if (!Array.isArray(profile)) throw new Error(`Unknown permission profile: ${op.permission_profile}`);
        grants.push(...profile);
      }
    }
    return normalizeList(grants);
  }
  // Match the managed module only; ignore comments and derive block depth from its keys.
  const lines = content.split(/\r?\n/).map((line) => line.replace(/(?:^|\s+)#.*$/, '').trimEnd()).filter(Boolean);
  const permissions = [];
  const parents = [];
  for (let i = 0; i < lines.length; i++) {
    const text = lines[i].trimStart();
    const depth = lines[i].length - text.length;
    // A sequence marker can align with its parent key, unlike a sibling mapping.
    const sequence = /^-(?:\s|$)/.test(text);
    while (parents.length && (parents.at(-1).depth > depth ||
      (parents.at(-1).depth === depth && !sequence))) parents.pop();
    const field = text.match(/^(?:-\s+)?required_permissions:\s*(.*)$/);
    if (field && parents.map(({ key }) => key).join('.') === 'managed.module.contributions') {
      let list = field[1];
      if (list.startsWith('[')) {
        while (!list.endsWith(']') && i + 1 < lines.length) list += ' ' + lines[++i].trim();
        if (!list.endsWith(']')) throw new Error('unterminated required_permissions');
        permissions.push(...list.slice(1, -1).split(','));
      } else if (!list) {
        while (i + 1 < lines.length && lines[i + 1].search(/\S/) >= depth && /^\s*-\s/.test(lines[i + 1])) {
          permissions.push(lines[++i].trim().slice(1));
        }
      }
    } else if (text.endsWith(':')) {
      parents.push({ depth, key: text.slice(0, -1) });
    }
  }
  return normalizeList(permissions.map((value) => value.trim().replace(/^(['"])(.*)\1$/, '$2')));
}

function readRuntimeField(content, fieldName, fallback = '') {
  if (content.trimStart().startsWith('{')) {
    return String(JSON.parse(content).runtime?.[fieldName] ?? fallback);
  }
  const escapedField = fieldName.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  const lines = content.split(/\r?\n/);
  const runtimeIndex = lines.findIndex((line) => /^runtime:\s*$/.test(line));
  if (runtimeIndex < 0) return fallback;
  for (const line of lines.slice(runtimeIndex + 1)) {
    if (line && !line.startsWith('  ')) break;
    const match = line.match(new RegExp(`^  ${escapedField}:\\s*(.+)$`));
    if (match) return match[1].trim();
  }
  return fallback;
}

// Match the host's catalog_plugin_type, not its internal installation route.
function catalogPluginType(manifest, slotCodes) {
  const version = readField(manifest, 'manifest_version');
  const kind = readField(manifest, 'consumption_kind', version === '2' ? '' : 'runtime_extension');
  if (!['runtime_extension', 'host_extension', 'capability_plugin'].includes(kind)) {
    throw new Error(`unsupported consumption_kind: ${kind}`);
  }
  if (version === '2') {
    const inline = manifest.match(/^managed:[ \t]*(\{.*\})[ \t]*$/m);
    const managed = manifest.trimStart().startsWith('{') ? JSON.parse(manifest).managed
      : inline ? JSON.parse(inline[1]) : null;
    const block = /^managed:[ \t]*(?:#.*)?\r?\n(?:[ \t]*(?:#.*)?\r?\n)*[ \t]+[\w-]+:/m.test(manifest);
    if (!block && (!managed || typeof managed !== 'object' || Array.isArray(managed))) {
      throw new Error('manifest version 2 requires managed metadata');
    }
    if (inline && /^managed_service: *$/m.test(manifest) && !hasManagedServiceOperations(manifest)) {
      throw new Error('invalid inline managed service operations');
    }
    return kind;
  }
  if (kind !== 'runtime_extension') return kind;
  // Unversioned legacy metadata can omit the provider slot.
  if (!version && slotCodes.length === 0) return 'model_provider';
  if (slotCodes.length !== 1) {
    throw new Error('runtime extension manifest must declare exactly one publishable slot');
  }
  const [slot] = slotCodes;
  if (!['model_provider', 'data_source', 'network_egress_provider', 'provider_distribution_rule'].includes(slot)) {
    throw new Error(`unsupported runtime extension slot: ${slot}`);
  }
  return slot;
}

function normalizeList(values) {
  return [...new Set(values.map((value) => value.trim()).filter(Boolean))]
    .sort(compareText);
}

function compareText(left, right) {
  if (left < right) return -1;
  if (left > right) return 1;
  return 0;
}

function parseManifestMetadata(content) {
  if (content.trimStart().startsWith('{')) {
    const metadata = JSON.parse(content).metadata;
    return { label: metadata?.label ?? {}, description: metadata?.description ?? {} };
  }
  const lines = content.split(/\r?\n/);
  const metadata = {
    label: {},
    description: {},
  };
  let currentSection = null;

  for (let index = 0; index < lines.length; index += 1) {
    const line = lines[index];

    if (/^metadata:\s*$/.test(line)) {
      for (let cursor = index + 1; cursor < lines.length; cursor += 1) {
        const nested = lines[cursor];
        if (!nested.trim()) {
          continue;
        }
        if (!nested.startsWith('  ')) {
          break;
        }
        const sectionMatch = nested.match(/^  (label|description):\s*$/);
        if (sectionMatch) {
          currentSection = sectionMatch[1];
          continue;
        }
        const localeMatch = nested.match(/^    ([^:]+):\s*(.+)\s*$/);
        if (currentSection && localeMatch) {
          metadata[currentSection][localeMatch[1].trim()] = localeMatch[2].trim();
        }
      }
      break;
    }
  }

  return metadata;
}

function buildI18nSummary(i18nDir) {
  if (!fs.existsSync(i18nDir)) {
    return {
      default_locale: null,
      available_locales: [],
      bundles: {},
    };
  }

  const availableLocales = fs
    .readdirSync(i18nDir)
    .filter((name) => name.endsWith('.json'))
    .map((name) => path.basename(name, '.json'))
    .sort((left, right) => left.localeCompare(right));
  const defaultLocale = availableLocales.includes('en_US') ? 'en_US' : (availableLocales[0] ?? null);
  const bundles = Object.fromEntries(
    availableLocales.map((locale) => [
      locale,
      JSON.parse(fs.readFileSync(path.join(i18nDir, `${locale}.json`), 'utf8')),
    ])
  );

  return {
    default_locale: defaultLocale,
    available_locales: availableLocales,
    bundles,
  };
}

function applyManifestMetadataToI18nSummary(i18nSummary, manifestMetadata) {
  const locales = new Set([
    ...Object.keys(i18nSummary?.bundles || {}),
    ...Object.keys(manifestMetadata.label || {}),
    ...Object.keys(manifestMetadata.description || {}),
  ]);

  for (const locale of locales) {
    const existingBundle = i18nSummary.bundles[locale];
    const nextBundle =
      existingBundle && typeof existingBundle === 'object' && !Array.isArray(existingBundle)
        ? { ...existingBundle }
        : {};
    const existingPlugin =
      nextBundle.plugin && typeof nextBundle.plugin === 'object' && !Array.isArray(nextBundle.plugin)
        ? { ...nextBundle.plugin }
        : {};

    if (manifestMetadata.label[locale]) {
      existingPlugin.label = manifestMetadata.label[locale];
    }
    if (manifestMetadata.description[locale]) {
      existingPlugin.description = manifestMetadata.description[locale];
    }

    if (Object.keys(existingPlugin).length > 0) {
      nextBundle.plugin = existingPlugin;
    }

    i18nSummary.bundles[locale] = nextBundle;
  }

  i18nSummary.available_locales = Array.from(locales).sort((left, right) =>
    left.localeCompare(right)
  );
  if (!i18nSummary.default_locale && i18nSummary.available_locales.length > 0) {
    i18nSummary.default_locale = i18nSummary.available_locales.includes('en_US')
      ? 'en_US'
      : i18nSummary.available_locales[0];
  }

  return i18nSummary;
}

function compareArtifacts(left, right) {
  return [
    left.os || '',
    left.arch || '',
    left.libc || '',
    left.rust_target || '',
  ]
    .join(':')
    .localeCompare(
      [
        right.os || '',
        right.arch || '',
        right.libc || '',
        right.rust_target || '',
      ].join(':')
    );
}

function normalizeArtifact(artifact) {
  if (!artifact || typeof artifact !== 'object' || Array.isArray(artifact)) {
    return artifact;
  }

  const checksum =
    typeof artifact.checksum === 'string'
      ? artifact.checksum.replace(/^sha256:\\+/, 'sha256:')
      : artifact.checksum;

  return {
    ...artifact,
    checksum,
  };
}

function isExternalAssetUrl(value) {
  return /^https?:\/\//.test(value) || value.startsWith('data:');
}

function toPosixPath(value) {
  return value.split(path.sep).join('/');
}

function repositoryLocator(repositoryRoot, filePath) {
  const locator = path.relative(repositoryRoot, filePath);
  if (!locator || path.isAbsolute(locator) || locator === '..' || locator.startsWith(`..${path.sep}`)) {
    throw new Error('provider manifest must be inside repositoryRoot');
  }
  return toPosixPath(locator);
}

function resolveRegistryIcon(pluginDir, manifestIcon) {
  const trimmedIcon = manifestIcon.trim().replace(/^(['"])(.*)\1$/, '$2').trim();
  if (!trimmedIcon) {
    return null;
  }

  if (isExternalAssetUrl(trimmedIcon)) {
    return trimmedIcon;
  }

  if (trimmedIcon !== '_assets/icon.svg') {
    throw new Error(`manifest icon must use canonical path _assets/icon.svg, got: ${trimmedIcon}`);
  }

  const assetPath = path.join(pluginDir, '_assets', 'icon.svg');
  if (!fs.existsSync(assetPath) || !fs.statSync(assetPath).isFile()) {
    throw new Error(`declared manifest icon not found at ${assetPath}`);
  }

  return `data:image/svg+xml;base64,${fs.readFileSync(assetPath).toString('base64')}`;
}

export function buildRegistryEntry({ pluginDir, providerCode, version, artifacts, repositoryRoot = repoRoot }) {
  const manifestPath = path.resolve(pluginDir, 'manifest.yaml');
  const manifest = fs.readFileSync(manifestPath, 'utf8');
  const publisherNamespace = readField(manifest, 'publisher_namespace', '');
  if (!publisherNamespace) {
    throw new Error('manifest publisher_namespace must be a non-empty string');
  }
  const slotCodes = readListField(manifest, 'slot_codes');
  const pluginType = catalogPluginType(manifest, slotCodes);
  const runtimeCapabilities = manifest.trimStart().startsWith('{')
    ? normalizeList(JSON.parse(manifest).runtime?.capabilities ?? [])
    : readListField((manifest.match(/^runtime:[ \t]*\r?\n((?:  .*\r?\n?)*)/m)?.[1] ?? '').replace(/^  /gm, ''), 'capabilities');
  const manifestMetadata = parseManifestMetadata(manifest);
  const icon = resolveRegistryIcon(pluginDir, readField(manifest, 'icon', ''));
  const isDataSource = pluginType === 'data_source';
  const needsProvider = ['model_provider', 'network_egress_provider'].includes(pluginType);
  const pluginId = readField(manifest, 'plugin_id', providerCode);
  const code = isDataSource ? pluginId.split('@', 1)[0] : providerCode;
  if (!code || /[/\\]/.test(code)) throw new Error('invalid registry definition code');
  const definition = `${isDataSource ? 'datasource' : 'provider'}/${code}.yaml`;
  const definitionPath = path.join(pluginDir, definition);
  const definitionYaml = fs.existsSync(definitionPath) ? fs.readFileSync(definitionPath, 'utf8') : '';
  if ((isDataSource || needsProvider) && !definitionYaml) {
    throw new Error(`${pluginType} registry metadata requires ${definition}`);
  }
  if (isDataSource && readField(definitionYaml, 'source_code') !== code) {
    throw new Error(`${definition} source_code must match ${code}`);
  }
  const i18nSummary = applyManifestMetadataToI18nSummary(
    buildI18nSummary(path.join(pluginDir, 'i18n')),
    manifestMetadata
  );

  return {
    plugin_id: `${publisherNamespace}.${pluginId}`,
    plugin_type: pluginType,
    publisher_namespace: publisherNamespace,
    manifest_locator: repositoryLocator(repositoryRoot, manifestPath),
    provider_code: providerCode,
    slot_codes: normalizeList(slotCodes),
    required_permissions: contributionPermissions(manifest),
    ...(runtimeCapabilities.length ? { runtime_capabilities: runtimeCapabilities } : {}),
    keywords: readListField(manifest, 'keywords'),
    display_name:
      readField(definitionYaml, 'display_name', '') ||
      i18nSummary.bundles[i18nSummary.default_locale]?.provider?.label ||
      readField(manifest, 'display_name', '') ||
      providerCode,
    icon,
    protocol: isDataSource ? 'data_source' : readField(definitionYaml, 'protocol', '') || readRuntimeField(manifest, 'protocol', providerCode),
    contract_version: readField(manifest, 'contract_version', ''),
    latest_version: version,
    minimum_host_version: readField(manifest, 'minimum_host_version', '0.1.0'),
    help_url: nullableField(definitionYaml, 'help_url'),
    model_discovery_mode: needsProvider ? readField(definitionYaml, 'model_discovery', 'hybrid') : 'not_applicable',
    i18n_summary: i18nSummary,
    artifacts: [...(Array.isArray(artifacts) ? artifacts : [])]
      .map(normalizeArtifact)
      .sort(compareArtifacts),
  };
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const pluginDir = process.argv[2];
  const providerCode = process.argv[3];
  const version = process.argv[4];
  const artifactsJson = process.argv[5];

  if (!pluginDir || !providerCode || !version || !artifactsJson) {
    throw new Error(
      'Usage: node scripts/build-registry-entry.mjs <plugin-dir> <provider-code> <version> <artifacts-json>'
    );
  }

  const entry = buildRegistryEntry({
    pluginDir,
    providerCode,
    version,
    artifacts: JSON.parse(artifactsJson),
  });
  process.stdout.write(`${JSON.stringify(entry)}\n`);
}
