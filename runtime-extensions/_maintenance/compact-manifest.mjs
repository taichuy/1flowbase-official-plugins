export function compactManifest(manifest, profiles, profileFor) {
  // A reference always indexes the next layer. Never intern a layer's own
  // root, so each recursion strictly decreases the remaining schema depth.
  const layers = [];
  function intern(roots, first = false) {
    const counts = new Map();
    const indices = new Map();
    const fragments = [];
    function visit(value, collect, eligible = true) {
      if (Array.isArray(value)) return value.map(item => visit(item, collect));
      if (!value || typeof value !== 'object') return value;
      const key = JSON.stringify(value);
      if (collect) {
        counts.set(key, (counts.get(key) ?? 0) + 1);
        if (counts.get(key) > 1 && eligible) return;
      }
      else if (eligible && counts.get(key) > 1 && key.length * (counts.get(key) - 1) > JSON.stringify({ $s: fragments.length }).length * counts.get(key) + 1) {
        if (!indices.has(key)) indices.set(key, fragments.push(value) - 1);
        return { $s: indices.get(key) };
      }
      return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, visit(v, collect)]));
    }
    roots.forEach(root => visit(root, true, first));
    const result = roots.map(root => visit(root, false, first));
    if (!first) layers.push(result);
    if (fragments.length) intern(fragments);
    return result;
  }
  const operations = manifest.managed_service.operations;
  const prefix = `/api/console/managed-services/${manifest.plugin_id}`;
  const schemas = intern(operations.flatMap(op => [op.input_schema, op.output_schema]), true);
  // Encode repeated ordered key sets only when the dictionary pays for itself.
  const shapes = new Map();
  function shape(value) {
    if (!value || typeof value !== 'object') return value;
    if (Array.isArray(value)) return value.map(shape);
    const key = JSON.stringify(Object.keys(value));
    let item = shapes.get(key);
    if (!item) shapes.set(key, item = { key, count: 0 });
    item.count++;
    for (const name of Object.keys(value)) value[name] = shape(value[name]);
    return item.index === undefined ? value : { $k: [item.index, ...Object.values(value)] };
  }
  shape([schemas, layers]);
  const keys = [];
  for (const item of [...shapes.values()].sort((a, b) => b.count - a.count)) {
    const overhead = JSON.stringify({ $k: [keys.length] }).length;
    if ((item.key.length - overhead) * item.count > item.key.length + 1) {
      item.index = keys.push(JSON.parse(item.key)) - 1;
    }
  }
  manifest.schema_keys = keys;
  manifest.permission_profiles = profiles;
  manifest.schema_fragments = shape(layers);
  manifest.managed_service.operations = operations.map(({ contribution_id, path, ...op }, index) => {
    const profile = profileFor(op.handler);
    if (contribution_id !== op.interface_id || !path.startsWith(`${prefix}/`) || !Object.hasOwn(profiles, profile)) {
      throw new Error(`Invalid compact operation ${op.interface_id}`);
    }
    return { ...op, path: path.slice(prefix.length), permission_profile: profile,
      input_schema: shape(schemas[index * 2]), output_schema: shape(schemas[index * 2 + 1]) };
  });
}
