import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';

export const CATALOG_CATEGORIES = Object.freeze([
  'agent-flow',
  'applications-demo',
  'capability-plugins',
  'host-extensions',
  'i18n',
  'mcp',
  'runtime-extensions',
]);

export const CATALOG_SCHEMA_VERSION = '1flowbase.extension-catalog/v1';
export const CATALOG_SEARCH_SCHEMA_VERSION = '1flowbase.extension-catalog-search/v1';
export const CATALOG_STATE_SCHEMA_VERSION = '1flowbase.extension-catalog-state/v1';
export const DEFAULT_PAGE_SIZE = 100;
export const DEFAULT_RAW_BASE_URL =
  process.env.EXTENSION_CATALOG_RAW_BASE_URL ||
  'https://raw.githubusercontent.com/taichuy/1flowbase-official-plugins/main';

const ENTRY_FILE = 'catalog-entry.json';
const SOURCE_ENTRY_FIELDS = Object.freeze([
  'checksum',
  'description',
  'download_locator',
  'host_version_requirement',
  'name',
  'signature',
  'source',
  'version',
]);

function json(value) {
  return `${JSON.stringify(value, null, 2)}\n`;
}

function sha256(bytes) {
  return `sha256:${crypto.createHash('sha256').update(bytes).digest('hex')}`;
}

function posix(relativePath) {
  return relativePath.split(path.sep).join('/');
}

function relative(repoRoot, filePath) {
  return posix(path.relative(repoRoot, filePath));
}

function rawUrl(rawBaseUrl, relativePath) {
  return `${rawBaseUrl.replace(/\/+$/, '')}/${relativePath}`;
}

function readJson(filePath) {
  return JSON.parse(fs.readFileSync(filePath, 'utf8'));
}

function readJsonIfExists(filePath) {
  return fs.existsSync(filePath) ? readJson(filePath) : null;
}

function directoryNames(root) {
  if (!fs.existsSync(root)) return [];
  return fs.readdirSync(root, { withFileTypes: true })
    .filter((entry) => entry.isDirectory())
    .map((entry) => entry.name)
    .sort(compareText);
}

function compareText(left, right) {
  if (left < right) return -1;
  if (left > right) return 1;
  return 0;
}

function cursorFor(entries, offset) {
  if (offset === 0) return 'start';
  return Buffer.from(`after:${entries[offset - 1].id}`, 'utf8').toString('base64url');
}

function catalogPaths(repoRoot, category) {
  const categoryRoot = path.join(repoRoot, category);
  const catalogRoot = path.join(categoryRoot, 'catalog', 'v1');
  return {
    categoryRoot,
    catalogRoot,
    pagesRoot: path.join(catalogRoot, 'pages'),
    indexPath: path.join(catalogRoot, 'index.json'),
    searchIndexPath: path.join(catalogRoot, 'search-index.json'),
    maintenanceRoot: path.join(categoryRoot, '_maintenance'),
    statePath: path.join(categoryRoot, '_maintenance', 'catalog-state.json'),
  };
}

function assertString(value, field, { allowEmpty = false } = {}) {
  if (typeof value !== 'string' || (!allowEmpty && value.length === 0)) {
    throw new Error(`${field} must be a${allowEmpty ? '' : ' non-empty'} string`);
  }
}

function normalizeEntry(category, organization, artifact, source) {
  const slotCodes = normalizeStringList(source.slot_codes, `${category}:${organization}/${artifact}.slot_codes`);
  const keywords = normalizeStringList(source.keywords, `${category}:${organization}/${artifact}.keywords`);
  const entry = {
    id: `${category}:${organization}/${artifact}`,
    name: source.name,
    category,
    organization,
    artifact,
    version: source.version,
    description: source.description,
    slot_codes: slotCodes,
    keywords,
    host_version_requirement: source.host_version_requirement,
    source: source.source,
    signature: source.signature ?? null,
    checksum: source.checksum ?? null,
    download_locator: source.download_locator,
  };
  for (const field of ['name', 'version', 'host_version_requirement']) {
    assertString(entry[field], `${entry.id}.${field}`);
  }
  assertString(entry.description, `${entry.id}.description`, { allowEmpty: true });
  if (!entry.source || typeof entry.source !== 'object') {
    throw new Error(`${entry.id}.source must be an object`);
  }
  assertString(entry.source.kind, `${entry.id}.source.kind`);
  assertString(entry.source.locator, `${entry.id}.source.locator`);
  if (!entry.download_locator || typeof entry.download_locator !== 'object') {
    throw new Error(`${entry.id}.download_locator must be an object`);
  }
  assertString(entry.download_locator.kind, `${entry.id}.download_locator.kind`);
  if (entry.checksum !== null && !/^sha256:[a-f0-9]{64}$/.test(entry.checksum)) {
    throw new Error(`${entry.id}.checksum must be null or a sha256 digest`);
  }
  if (entry.source.distribution_kind !== undefined) {
    if (entry.source.distribution_kind !== 'client_collector' || category !== 'runtime-extensions') {
      throw new Error(`${entry.id}.source.distribution_kind is unsupported`);
    }
    const collector = entry.source.client_collector;
    if (!collector || typeof collector !== 'object' || collector.execution_target !== 'client' ||
        collector.protocol_version !== '1flowbase.agent-logs/v1' || collector.collector_code !== artifact ||
        ['collector_code', 'source_client', 'display_name'].some(field => typeof collector[field] !== 'string' || !collector[field])) {
      throw new Error(`${entry.id}.source.client_collector is invalid`);
    }
    if (entry.download_locator.kind !== 'release_asset' || !entry.download_locator.locator || !entry.checksum ||
        entry.signature?.algorithm !== 'ed25519' || !entry.signature.key_id || !entry.signature.signature || entry.slot_codes.length) {
      throw new Error(`${entry.id} client collector requires one signed release asset and no server slots`);
    }
  } else if (entry.source.client_collector !== undefined) {
    throw new Error(`${entry.id}.source.client_collector requires distribution_kind`);
  }
  return entry;
}

function normalizeStringList(value, field) {
  if (value === undefined || value === null) return [];
  if (!Array.isArray(value) || value.some((item) => typeof item !== 'string' || item.trim().length === 0)) {
    throw new Error(`${field} must be an array of non-empty strings`);
  }
  return [...new Set(value.map((item) => item.trim()))].sort(compareText);
}

function normalizeSearchText(value) {
  return value.normalize('NFKC').trim().replace(/\s+/g, ' ').toLocaleLowerCase('en-US');
}

function normalizeSearchList(values) {
  return [...new Set(values.map(normalizeSearchText))].sort(compareText);
}

function compareCollectorVersions(source, published) {
  // Collector releases use three numeric components, without prerelease labels.
  // Compare integers directly so version ordering has no machine-number size bound.
  if (![source, published].every((version) => typeof version === 'string' && /^\d+\.\d+\.\d+$/.test(version))) {
    throw new Error('client collector versions must have three numeric components');
  }
  const sourceParts = source.split('.').map(BigInt);
  const publishedParts = published.split('.').map(BigInt);
  for (let index = 0; index < sourceParts.length; index++) {
    if (sourceParts[index] !== publishedParts[index]) {
      return sourceParts[index] > publishedParts[index] ? 1 : -1;
    }
  }
  return 0;
}

function discoverCanonicalEntries(repoRoot, category) {
  const root = path.join(repoRoot, category);
  const entries = [];
  for (const organizationDirectory of directoryNames(root).filter((name) => name.startsWith('@'))) {
    const organization = organizationDirectory.slice(1);
    for (const artifact of directoryNames(path.join(root, organizationDirectory))) {
      const manifestPath = path.join(root, organizationDirectory, artifact, ENTRY_FILE);
      if (!fs.existsSync(manifestPath)) continue;
      const source = readJson(manifestPath);
      const fields = Object.keys(source).sort();
      const allowedFields = [...SOURCE_ENTRY_FIELDS, 'keywords', 'slot_codes'].sort();
      if (SOURCE_ENTRY_FIELDS.some((field) => !fields.includes(field)) ||
          fields.some((field) => !allowedFields.includes(field))) {
        throw new Error(`${relative(repoRoot, manifestPath)} fields must exactly match the v1 source entry contract`);
      }
      const normalized = normalizeEntry(category, organization, artifact, source);
      if (normalized.source.distribution_kind === 'client_collector') {
        const manifest = readJson(path.join(path.dirname(manifestPath), 'collector-manifest.json'));
        const versionOrder = compareCollectorVersions(manifest.version, normalized.version);
        // Source can advance before the immutable distribution is built and signed.
        // Until publish verifies new bytes, retain the last published catalog snapshot.
        // Same-version metadata must still match; a future/unbuilt catalog is rejected.
        if (manifest.distribution_kind !== 'client_collector' || manifest.organization !== organization ||
            manifest.artifact_id !== artifact || manifest.collector_code !== artifact || versionOrder < 0 ||
            (versionOrder === 0 && (
              manifest.minimum_host_version !== normalized.host_version_requirement.replace(/^>=/, '') ||
              Object.entries(normalized.source.client_collector).some(([field, value]) => manifest[field] !== value)))) {
          throw new Error(`${relative(repoRoot, manifestPath)} collector metadata does not match manifest`);
        }
        // Presentation assets belong to the catalog, not the immutable signed distribution.
        const iconPath = path.join(path.dirname(manifestPath), '_assets', 'icon.svg');
        if (fs.existsSync(iconPath)) {
          normalized.source.icon = `data:image/svg+xml;base64,${fs.readFileSync(iconPath).toString('base64')}`;
        }
      }
      entries.push(normalized);
    }
  }
  return entries;
}

function agentFlowEntries(repoRoot) {
  const catalog = readJsonIfExists(
    path.join(repoRoot, 'agent-flow', 'releases', 'v1', 'catalog.json'),
  );
  if (!catalog) return [];
  if (catalog.schema_version !== '1flowbase.agent-flow-catalog/v1' ||
      !Array.isArray(catalog.templates)) {
    throw new Error('invalid signed Agent Flow release catalog');
  }
  return catalog.templates.flatMap((template) => {
    const latest = [...(template.versions || [])]
      .sort((left, right) => right.release_version - left.release_version)[0];
    if (!latest) return [];
    return [normalizeEntry('agent-flow', template.organization, template.artifact, {
      name: latest.application.name || template.artifact,
      version: String(latest.release_version),
      description: latest.application.description || '',
      host_version_requirement: latest.exported_from_system_version,
      source: { kind: 'agent_flow_release', locator: template.source_path },
      signature: {
        algorithm: latest.algorithm,
        key_id: latest.key_id,
        signature: latest.signature,
      },
      checksum: latest.checksum,
      download_locator: { kind: 'https', locator: latest.download_url },
    })];
  });
}

function applicationTemplateEntries(repoRoot) {
  const catalog = readJsonIfExists(path.join(repoRoot, 'applications-demo/releases/v1/catalog.json'));
  if (!catalog) return [];
  if (catalog.schema_version !== '1flowbase.application-template-catalog/v1' || !Array.isArray(catalog.templates)) throw new Error('invalid application template release catalog');
  return catalog.templates.flatMap(template => {
    const latest = [...(template.versions || [])].sort((a, b) => b.release_version - a.release_version)[0];
    if (!latest) return [];
    return [normalizeEntry('applications-demo', template.organization, template.artifact, {
      name: latest.name, version: String(latest.release_version), description: latest.description,
      host_version_requirement: latest.exported_from_system_version,
      source: { kind: 'application_template_release', locator: template.source_path, metadata: { template_id: latest.template_id, release_version: latest.release_version } },
      signature: { algorithm: latest.algorithm, key_id: latest.key_id, signature: latest.signature },
      checksum: latest.checksum,
      download_locator: { kind: 'https', locator: latest.download_url },
      keywords: ['application', 'template'],
    })];
  });
}

function mcpEntries(repoRoot) {
  const catalogPath = path.join(repoRoot, 'mcp', 'catalog.json');
  const catalog = readJsonIfExists(catalogPath);
  if (!catalog) return [];
  return (catalog.bundles || []).flatMap((bundle) => {
    const sourcePath = `mcp/@${bundle.organization}/${bundle.bundle_id}/manifest.json`;
    if (!fs.existsSync(path.join(repoRoot, sourcePath))) return [];
    const latest = catalog.schema_version === '1flowbase.mcp-catalog/v2'
      ? [...(bundle.versions || [])]
        .sort((left, right) => right.bundle_version.localeCompare(left.bundle_version, undefined, { numeric: true }))[0]
      : catalog.version === 1
        ? {
            bundle_version: bundle.latest_version,
            locale: bundle.locale,
            minimum_host_version: bundle.minimum_host_version,
            release_tag: bundle.release_tag,
            download_url: bundle.download_url,
            checksum: bundle.artifact_sha256 ?? null,
            algorithm: null,
            key_id: null,
            signature: null,
          }
        : null;
    if (catalog.schema_version !== '1flowbase.mcp-catalog/v2' && catalog.version !== 1) {
      throw new Error('invalid MCP release catalog');
    }
    if (!latest) return [];
    return [normalizeEntry('mcp', bundle.organization, bundle.bundle_id, {
      name: bundle.bundle_id,
      version: latest.bundle_version,
      description: `Official ${latest.locale} MCP bundle`,
      host_version_requirement: `>=${latest.minimum_host_version}`,
      source: {
        kind: 'mcp_bundle_manifest',
        locator: sourcePath,
        publisher_registry: 'mcp/catalog.json',
        release_tag: latest.release_tag,
        locale: latest.locale,
        exported_from_system_version: latest.exported_from_system_version,
      },
      signature: latest.algorithm ? {
        algorithm: latest.algorithm,
        key_id: latest.key_id,
        signature: latest.signature,
      } : null,
      checksum: latest.checksum,
      download_locator: { kind: 'release_asset', locator: latest.download_url },
    })];
  });
}

function i18nEntries(repoRoot) {
  const sourceRoot = path.join(repoRoot, 'i18n', '@taichuy', 'platform');
  const releaseCatalog = readJsonIfExists(path.join(repoRoot, 'i18n', 'releases', 'v1', 'catalog.json'));
  if (!fs.existsSync(sourceRoot) || !releaseCatalog) return [];
  if (releaseCatalog.schema_version !== '1flowbase.i18n-release-catalog/v1' ||
      !Array.isArray(releaseCatalog.releases)) {
    throw new Error('invalid signed i18n release catalog');
  }
  const latest = [...releaseCatalog.releases]
    .sort((left, right) => right.version.localeCompare(left.version, undefined, { numeric: true }))[0];
  if (!latest) return [];
  return [normalizeEntry('i18n', 'taichuy', 'platform', {
    name: '1flowbase platform translations',
    version: latest.version,
    description: 'Official 1flowbase platform translation catalog',
    host_version_requirement: '*',
    source: {
      kind: 'i18n_source_tree',
      locator: 'i18n/@taichuy/platform',
      publisher_registry: 'i18n/releases/v1/catalog.json',
      release_tag: latest.release_tag,
    },
    signature: {
      algorithm: latest.algorithm,
      key_id: latest.key_id,
      signature: latest.signature,
    },
    checksum: latest.checksum,
    download_locator: {
      kind: 'release_asset',
      locator: latest.download_url,
    },
  })];
}

function runtimeEntries(repoRoot) {
  const registryPath = path.join(repoRoot, 'official-registry.json');
  const registry = readJsonIfExists(registryPath);
  if (!registry) return [];
  return (registry.plugins || []).flatMap((plugin) => {
    assertString(plugin.manifest_locator, `${plugin.provider_code}.manifest_locator`);
    const sourcePath = posix(plugin.manifest_locator);
    const manifestPath = path.resolve(repoRoot, sourcePath);
    const relativeManifestPath = path.relative(repoRoot, manifestPath);
    if (path.isAbsolute(sourcePath) || sourcePath.includes('\\') || path.posix.normalize(sourcePath) !== sourcePath ||
        relativeManifestPath === '..' || relativeManifestPath.startsWith(`..${path.sep}`)) {
      throw new Error(`${plugin.provider_code}.manifest_locator must be repository-relative`);
    }
    if (!fs.existsSync(manifestPath)) return [];
    const artifacts = (plugin.artifacts || []).map((artifact) => ({
      os: artifact.os,
      arch: artifact.arch,
      libc: artifact.libc ?? null,
      locator: artifact.download_url,
      checksum: artifact.checksum,
      signature: artifact.signature_algorithm && artifact.signing_key_id ? {
        algorithm: artifact.signature_algorithm,
        key_id: artifact.signing_key_id,
      } : null,
    }));
    const signaturePairs = new Set(artifacts
      .filter((artifact) => artifact.signature)
      .map((artifact) => `${artifact.signature.algorithm}:${artifact.signature.key_id}`));
    const description = plugin.i18n_summary?.bundles?.en_US?.plugin?.description || '';
    assertString(plugin.publisher_namespace, `${plugin.provider_code}.publisher_namespace`);
    return [normalizeEntry('runtime-extensions', plugin.publisher_namespace, plugin.provider_code, {
      name: plugin.display_name,
      version: plugin.latest_version,
      description,
      slot_codes: plugin.slot_codes,
      keywords: plugin.keywords,
      host_version_requirement: `>=${plugin.minimum_host_version}`,
      source: {
        kind: 'runtime_extension_manifest',
        locator: sourcePath,
        publisher_registry: 'official-registry.json',
        plugin_id: plugin.plugin_id,
        plugin_type: plugin.plugin_type,
        ...(plugin.runtime_capabilities ? { runtime_capabilities: plugin.runtime_capabilities } : {}),
        ...(plugin.required_permissions ? { required_permissions: plugin.required_permissions } : {}),
        contract_version: plugin.contract_version,
        provider_code: plugin.provider_code,
        protocol: plugin.protocol,
        model_discovery_mode: plugin.model_discovery_mode,
        icon: plugin.icon ?? null,
        help_url: plugin.help_url ?? null,
      },
      signature: signaturePairs.size === 1 ? (() => {
        const [algorithm, keyId] = [...signaturePairs][0].split(':');
        return { algorithm, key_id: keyId };
      })() : null,
      checksum: null,
      download_locator: { kind: 'platform_release_assets', artifacts },
    })];
  });
}

function publisherEntries(repoRoot, category, rawBaseUrl) {
  switch (category) {
    case 'agent-flow': return agentFlowEntries(repoRoot);
    case 'applications-demo': return applicationTemplateEntries(repoRoot);
    case 'i18n': return i18nEntries(repoRoot);
    case 'mcp': return mcpEntries(repoRoot);
    case 'runtime-extensions': return runtimeEntries(repoRoot);
    default: return [];
  }
}

export function discoverCatalogEntries({ repoRoot, category, rawBaseUrl = DEFAULT_RAW_BASE_URL }) {
  if (!CATALOG_CATEGORIES.includes(category)) throw new Error(`unsupported category ${category}`);
  const byId = new Map();
  for (const entry of publisherEntries(repoRoot, category, rawBaseUrl)) byId.set(entry.id, entry);
  // Explicit metadata in the canonical artifact directory overrides derived publisher metadata.
  for (const entry of discoverCanonicalEntries(repoRoot, category)) byId.set(entry.id, entry);
  return [...byId.values()].sort((left, right) => compareText(left.id, right.id));
}

function sourceFingerprint(entries) {
  return sha256(json(entries.map(({ catalog_page: _catalogPage, ...entry }) => entry)));
}

export function buildCategoryCatalog({
  repoRoot,
  category,
  pageSize = DEFAULT_PAGE_SIZE,
  rawBaseUrl = DEFAULT_RAW_BASE_URL,
  now = new Date(),
} = {}) {
  if (!repoRoot) throw new Error('repoRoot is required');
  if (!Number.isInteger(pageSize) || pageSize < 1) throw new Error('pageSize must be a positive integer');
  const paths = catalogPaths(repoRoot, category);
  const previousState = readJsonIfExists(paths.statePath);
  const entries = discoverCatalogEntries({ repoRoot, category, rawBaseUrl });
  const fingerprint = sourceFingerprint(entries);
  const changed = previousState?.source_fingerprint !== fingerprint || previousState?.page_size !== pageSize;
  const generatedAt = !changed && typeof previousState?.updated_at === 'string'
    ? previousState.updated_at
    : (typeof now === 'string' ? now : now.toISOString());
  const pageCount = Math.max(1, Math.ceil(entries.length / pageSize));
  const pageDocuments = [];
  const stateEntries = {};

  for (let page = 1; page <= pageCount; page += 1) {
    const offset = (page - 1) * pageSize;
    const pageEntries = entries.slice(offset, offset + pageSize).map((entry, index) => {
      const catalogEntry = { ...entry, catalog_page: page };
      stateEntries[entry.id] = {
        page,
        position: index + 1,
        source_fingerprint: sha256(json(entry)),
        checksum: entry.checksum,
      };
      return catalogEntry;
    });
    const cursor = cursorFor(entries, offset);
    const nextOffset = offset + pageSize;
    const nextCursor = nextOffset < entries.length ? cursorFor(entries, nextOffset) : null;
    const nextPagePath = nextCursor ? `${category}/catalog/v1/pages/${page + 1}.json` : null;
    const document = {
      schema_version: CATALOG_SCHEMA_VERSION,
      category,
      page,
      cursor,
      next_cursor: nextCursor,
      next_page_locator: nextPagePath ? rawUrl(rawBaseUrl, nextPagePath) : null,
      entries: pageEntries,
    };
    const bytes = json(document);
    pageDocuments.push({
      page,
      cursor,
      entry_count: pageEntries.length,
      checksum: sha256(bytes),
      locator: rawUrl(rawBaseUrl, `${category}/catalog/v1/pages/${page}.json`),
      filePath: path.join(paths.pagesRoot, `${page}.json`),
      document,
      bytes,
    });
  }

  const pageByNumber = new Map(pageDocuments.map((page) => [page.page, page]));
  const searchIndexDocument = {
    schema_version: CATALOG_SEARCH_SCHEMA_VERSION,
    category,
    generated_at: generatedAt,
    source_fingerprint: fingerprint,
    entries: entries.map((entry) => {
      const page = stateEntries[entry.id].page;
      const pageDocument = pageByNumber.get(page);
      return {
        id: entry.id,
        name: normalizeSearchText(entry.name),
        category: entry.category,
        organization: normalizeSearchText(entry.organization),
        artifact: normalizeSearchText(entry.artifact),
        version: entry.version,
        description: normalizeSearchText(entry.description),
        host_version_requirement: entry.host_version_requirement,
        source: entry.source,
        signature: entry.signature,
        checksum: entry.checksum,
        slot_codes: entry.slot_codes,
        keywords: normalizeSearchList(entry.keywords),
        catalog_page: {
          page,
          cursor: pageDocument.cursor,
          checksum: pageDocument.checksum,
          locator: pageDocument.locator,
        },
      };
    }),
  };
  const searchIndexBytes = json(searchIndexDocument);

  const indexDocument = {
    schema_version: CATALOG_SCHEMA_VERSION,
    category,
    generated_at: generatedAt,
    page_size: pageSize,
    total_entries: entries.length,
    first_page: {
      page: 1,
      cursor: 'start',
      locator: pageDocuments[0].locator,
    },
    search_index: {
      schema_version: CATALOG_SEARCH_SCHEMA_VERSION,
      entry_count: entries.length,
      checksum: sha256(searchIndexBytes),
      locator: rawUrl(rawBaseUrl, `${category}/catalog/v1/search-index.json`),
    },
    pages: pageDocuments.map(({ page, cursor, entry_count, checksum, locator }) => ({
      page, cursor, entry_count, checksum, locator,
    })),
  };
  const stateDocument = {
    schema_version: CATALOG_STATE_SCHEMA_VERSION,
    category,
    updated_at: generatedAt,
    page_size: pageSize,
    source_fingerprint: fingerprint,
    entries: stateEntries,
  };
  return { paths, indexDocument, pageDocuments, searchIndexDocument, searchIndexBytes, stateDocument };
}

function expectedFiles(catalog) {
  return new Map([
    [catalog.paths.indexPath, json(catalog.indexDocument)],
    [catalog.paths.searchIndexPath, catalog.searchIndexBytes],
    ...catalog.pageDocuments.map((page) => [page.filePath, page.bytes]),
    [catalog.paths.statePath, json(catalog.stateDocument)],
  ]);
}

function stalePageFiles(catalog) {
  if (!fs.existsSync(catalog.paths.pagesRoot)) return [];
  const expected = new Set(catalog.pageDocuments.map((page) => path.resolve(page.filePath)));
  return fs.readdirSync(catalog.paths.pagesRoot, { withFileTypes: true })
    .filter((entry) => entry.isFile() && /^\d+\.json$/.test(entry.name))
    .map((entry) => path.join(catalog.paths.pagesRoot, entry.name))
    .filter((filePath) => !expected.has(path.resolve(filePath)));
}

export function updateCategoryCatalog(options = {}) {
  const catalog = buildCategoryCatalog(options);
  const changedFiles = [];
  for (const [filePath, bytes] of expectedFiles(catalog)) {
    if (!fs.existsSync(filePath) || fs.readFileSync(filePath, 'utf8') !== bytes) {
      changedFiles.push(filePath);
      if (!options.check) {
        fs.mkdirSync(path.dirname(filePath), { recursive: true });
        fs.writeFileSync(filePath, bytes);
      }
    }
  }
  for (const filePath of stalePageFiles(catalog)) {
    changedFiles.push(filePath);
    if (!options.check) fs.unlinkSync(filePath);
  }
  if (options.check && changedFiles.length > 0) {
    throw new Error(`${options.category} catalog drift: ${changedFiles.map((file) => relative(options.repoRoot, file)).join(', ')}`);
  }
  return {
    category: options.category,
    changed: changedFiles.length > 0,
    changedFiles,
    totalEntries: catalog.indexDocument.total_entries,
    pageCount: catalog.pageDocuments.length,
  };
}

export function updateExtensionCatalog({
  repoRoot,
  categories = CATALOG_CATEGORIES,
  ...options
} = {}) {
  return categories.map((category) => updateCategoryCatalog({
    ...options,
    repoRoot,
    category,
  }));
}
