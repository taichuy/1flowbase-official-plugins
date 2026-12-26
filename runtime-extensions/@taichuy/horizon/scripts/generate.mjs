import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { createHash } from "node:crypto";

export const pluginRoot = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "..",
);
const cargo = fs.readFileSync(path.join(pluginRoot, "Cargo.toml"), "utf8");
const version = cargo.match(/^version\s*=\s*"(\d+\.\d+\.\d+)"\s*$/m)?.[1];
if (!version) throw new Error("Missing Horizon package version");
const object = (properties = {}, required = [], extra = {}) => ({
  type: "object",
  properties,
  required,
  additionalProperties: false,
  ...extra,
});
const text = (description) => ({
  type: "string",
  minLength: 1,
  ...(description ? { description } : {}),
});
const clone = (value) => structuredClone(value);
const failure = object({ code: text() }, ["code"]);
const envelope = (properties, required = []) =>
  object({ success: { type: "boolean" }, ...properties, error: failure }, [
    "success",
    ...required,
  ]);
const input = (paths = {}, query = object(), body = object()) =>
  object({ path: object(paths, Object.keys(paths)), query, body }, [
    "path",
    "query",
    "body",
  ]);
function mcpArguments(locations, method) {
  const fields = {},
    required = [],
    mappings = [],
    descriptors = [];
  function add(name, schema, location, isRequired) {
    if (fields[name]) throw new Error(`Ambiguous parameter ${name}`);
    fields[name] = clone(schema);
    if (isRequired) required.push(name);
    mappings.push({
      interface_param: name,
      mcp_param: name,
      source: { kind: "mcp_argument", path: name },
      required: isRequired,
      description:
        schema.description ?? `Original Horizon ${location} parameter ${name}.`,
    });
    descriptors.push({
      name,
      field_type: schema.type ?? "object",
      parameter_type: location === "body" ? "json_body" : "url",
      description: schema.description ?? "",
      required: isRequired,
      schema: clone(schema),
    });
  }
  for (const location of ["path", "query"])
    for (const [name, schema] of Object.entries(
      locations[location].properties ?? {},
    ))
      add(
        name,
        schema,
        location,
        location === "path" ||
          (locations[location].required ?? []).includes(name),
      );
  if (!["GET", "DELETE", "HEAD"].includes(method)) {
    const body = locations.body;
    if (body.properties && Object.keys(body.properties).length) {
      for (const [name, schema] of Object.entries(body.properties))
        add(name, schema, "body", (body.required ?? []).includes(name));
    } else if (
      !body.properties ||
      Object.keys(body).some((key) =>
        ["oneOf", "anyOf", "allOf", "items"].includes(key),
      )
    ) {
      add("body", body, "body", true);
    }
  }
  return {
    parameter_schema_snapshot: object(fields, required),
    input_mapping: { interface_parameters: descriptors, mappings },
  };
}
const query = text("Search keywords");
const news = {
  query,
  days: { ...text("Time window in days"), enum: ["1", "3", "7", "30"] },
  edition: {
    ...text(
      "Regional edition. Omit for US Google edition and worldwide GDELT.",
    ),
    enum: ["cn", "us", "gb"],
  },
};
const operations = [
  ["list_channels", "List enabled sources and supported tools"],
  [
    "search_news",
    "Search enabled Google News and GDELT, deduplicated by URL",
    news,
    ["query"],
  ],
  ["search_google_news", "Search Google News RSS", news, ["query"]],
  ["search_gdelt", "Search GDELT articles", news, ["query"]],
  ["get_hackernews", "Read Hacker News front page"],
  [
    "get_hackernews_comments",
    "Read comments by story ID",
    { target: text("Numeric story_id from get_hackernews") },
    ["target"],
  ],
  [
    "get_github_releases",
    "List repository releases",
    { target: text("GitHub owner/repository") },
    ["target"],
  ],
  [
    "get_github_events",
    "List public GitHub user events",
    { target: text("GitHub login") },
    ["target"],
  ],
  ["get_rss_items", "Read configured RSS and Atom feeds"],
  ["get_reddit_posts", "Read configured Reddit communities"],
  ["get_telegram_messages", "Read configured public Telegram channels"],
  [
    "search_twitter",
    "Search X via Apify. Billable actor run; confirm cost before use.",
    { query },
    ["query"],
  ],
  [
    "get_company_news",
    "Read company news via OpenBB. Provider fees may apply.",
    {
      target: text("Ticker, e.g. AAPL"),
      provider: text("Installed OpenBB provider, default nasdaq"),
    },
    ["target"],
  ],
  ["settings", "View channel configuration"],
  ["save", "Save channel configuration"],
];
const config = {
  channel: text(),
  enabled: { type: "boolean" },
  targets: { type: "array", items: text() },
};
const summary = object({ ...config, has_key: { type: "boolean" } });
const array = (items) => ({ type: "array", items });
const registrations = operations.map(
  ([id, summaryText, params = {}, required = []]) => {
    const group = ["save", "settings"].includes(id)
      ? "admin"
      : id.startsWith("search_")
        ? "search"
        : "feeds";
    const body =
      id === "save"
        ? object(
            {
              ...config,
              key: {
                type: "string",
                secret: true,
                writeOnly: true,
                format: "password",
              },
            },
            Object.keys(config),
          )
        : object();
    const result =
      id === "save"
        ? { item: summary }
        : id === "settings"
          ? { items: array(summary) }
          : id === "list_channels"
            ? {
                items: array(object({ channel: text(), tools: array(text()) })),
              }
            : {
                status: text(),
                items: array({ type: "object" }),
                outcomes: array({ type: "object" }),
              };
    return {
      operation_id: id,
      handler: id,
      group,
      interface_id: `horizon.${id}`,
      contribution_id: `horizon.${id}`,
      method: ["save", "search_twitter"].includes(id) ? "POST" : "GET",
      path: `/api/console/managed-services/horizon/${id}`,
      summary: summaryText,
      description:
        summaryText +
        ". " +
        (group === "admin"
          ? "Administrator only."
          : "Only enabled sources are available. Inspect outcomes for upstream failures."),
      input_schema:
        id === "search_twitter"
          ? input({}, object(), object(params, required))
          : input({}, object(params, required), body),
      output_schema: envelope(result),
    };
  },
);
function generate(root, { check }) {
  const files = new Map();
  const write = (file, data) =>
    files.set(file, `${JSON.stringify(data, null, 2)}\n`);
  const tools = registrations.filter((op) => op.group !== "admin");
  const groups = [...new Set(tools.map((op) => op.group))].sort();
  const bindings = [];
  tools.forEach((op, index) => {
    const name = op.operation_id
      .replace(/([a-z0-9])([A-Z])/g, "$1_$2")
      .replaceAll(".", "_")
      .toLowerCase();
    const tool = {
      tool_id: `plugin.horizon.${name}`,
      name,
      short_description: op.summary,
      full_description: op.description,
      execution_target: {
        kind: "interface_wrapper",
        interface_id: op.interface_id,
      },
      ...mcpArguments(op.input_schema.properties, op.method),
      result_schema_snapshot: op.output_schema,
      output_mapping: {},
      max_inline_chars: null,
      response_fields: null,
      permission_code_snapshot: null,
      risk_level_snapshot: ["search_twitter", "get_company_news"].includes(
        op.handler,
      )
        ? "medium"
        : "low",
      status: "enabled",
    };
    // Bucket by group and tens, keeping each generated directory below 15 files.
    const withinGroup = tools
      .slice(0, index)
      .filter((item) => item.group === op.group).length;
    // Logical API groups can be named scripts/demo; physical runtime assets
    // must not use those source-only directory names filtered by the Host.
    const file = `tools/${Math.floor(groups.indexOf(op.group) / 10)}/api-${op.group}/${Math.floor(withinGroup / 10)}/${name}.json`;
    write(`_assets/mcp/${file}`, tool);
    bindings.push({
      group_path: `/${op.group}`,
      tool_id: tool.tool_id,
      display_alias: null,
      visible: true,
      sort_order: withinGroup,
    });
  });
  write("_assets/mcp/instances/horizon.json", {
    instance_id: "horizon",
    name: "Horizon",
    description_short: "Search news and read configured public sources.",
    status: "enabled",
    default_entry_path: "/",
    groups: [
      {
        path: "/",
        display_name: "Horizon",
        icon: "_assets/icon.svg",
        description_short: "News and feeds",
        enabled: true,
        sort_order: 0,
      },
      ...groups.map((group, index) => ({
        path: `/${group}`,
        display_name: group,
        description_short:
          group === "feeds"
            ? "Discover enabled channels, feeds and activity"
            : "Search news or X by keyword",
        enabled: true,
        sort_order: index + 1,
      })),
    ],
    bindings,
    discovery_policy: {
      list_default_limit: 20,
      list_max_depth: 3,
      list_regex_enabled: true,
      list_regex_max_length: 256,
      list_return_fields: ["id", "name", "short_description"],
    },
  });
  const hash = (value) =>
    `sha256:${createHash("sha256").update(value).digest("hex")}`;
  write("_assets/mcp/manifest.json", {
    schema_version: "1flowbase.mcp.bundle/v2",
    organization: "taichuy",
    bundle_id: "horizon",
    bundle_version: version,
    locale: "zh_Hans",
    minimum_host_version: "0.6.3",
    exported_from_system_version: "0.6.3",
    exported_at: "2026-12-26T00:00:00Z",
    files: [...files]
      .filter(([file]) => file.startsWith("_assets/mcp/"))
      .map(([file, bytes]) => ({
        path: file.slice("_assets/mcp/".length),
        kind: file.includes("/tools/") ? "tool" : "instance",
        sha256: hash(bytes),
      })),
  });
  const permissions = [
    "service.execute",
    "credential.manage",
    "network.http.request",
  ];
  const manifest = {
    manifest_version: 2,
    schema_version: "1flowbase.plugin.manifest/v2",
    plugin_id: "horizon",
    version,
    publisher_namespace: "taichuy",
    vendor: "Taichuy",
    display_name: "Horizon",
    description: "News search and public feeds with MCP.",
    icon: "_assets/icon.svg",
    source_kind: "official_registry",
    trust_level: "verified_official",
    consumption_kind: "runtime_extension",
    execution_mode: "process_per_call",
    slot_codes: [],
    binding_targets: ["system"],
    selection_mode: "assignment_then_select",
    minimum_host_version: "0.6.3",
    contract_version: "1flowbase.extension-bus/v1",
    permissions: {
      network: "outbound_only",
      secrets: "host_managed",
      storage: "host_managed",
      mcp: "none",
      subprocess: "deny",
    },
    runtime: {
      protocol: "stdio_json_multiplex_v1",
      entry: "bin/horizon",
      capabilities: ["runtime_host_call/v1"],
      limits: {},
    },
    managed: {
      module: {
        bus_version: "v1",
        module_id: "horizon",
        module_version: version,
        module_kind: "runtime",
        contributions: registrations.map((op) => ({
          contribution_id: op.contribution_id,
          contributor_module_id: "horizon",
          point_id: "1flowbase.managed-service.operation",
          contract_version: "1",
          required_permissions: permissions,
          mode: "append",
        })),
      },
      execution_bindings: registrations.map((op) => ({
        contribution_id: op.contribution_id,
        execution_mode: "process_per_call",
        runtime: {
          protocol: "stdio_json_multiplex_v1",
          entry: "bin/horizon",
          capabilities: ["runtime_host_call/v1"],
        },
        handler: op.handler,
      })),
    },
    managed_service: {
      scope: "system",
      worker_lifetime: "actor_scope",
      mcp_instance: {
        instance_id: "horizon",
        name: "Horizon",
        description: "Search news and read configured feeds.",
        template: {
          path: "_assets/mcp/manifest.json",
          sha256: hash(files.get("_assets/mcp/manifest.json")),
        },
        reset_on_activation: true,
      },
      feature: {
        feature_id: "horizon.management",
        label: "Horizon",
        description: "Search news and manage channels",
        route_id: "horizon",
        path: "/settings/horizon",
        icon: "bar-chart",
      },
      operations: registrations.map(
        ({ operation_id, group, handler, ...op }) => ({
          ...op,
          execution_concurrency:
            operation_id === "save" ? "serialized" : "parallel",
        }),
      ),
    },
    settings_pages: [
      {
        feature_id: "horizon.management",
        contribution_code: "horizon_settings",
        source_file: "ui/settings.tsx",
        language: "tsx",
      },
    ],
    keywords: ["horizon", "news", "feeds", "mcp"],
  };
  // Keep the runtime section in conventional YAML for the existing packager.
  // Managed bindings are a supported JSON-valued YAML field; operation records
  // remain one per line so generated manifests stay reviewable and bounded.
  const scalar = (value) =>
    typeof value === "string" && /^[A-Za-z0-9_./@-]+$/.test(value)
      ? value
      : JSON.stringify(value);
  const manifestLines = [];
  for (const [name, value] of Object.entries(manifest)) {
    if (name === "runtime") {
      manifestLines.push(
        "runtime:",
        ...Object.entries(value).map(
          ([key, item]) => `  ${key}: ${scalar(item)}`,
        ),
      );
    } else if (name === "managed_service") {
      manifestLines.push("managed_service:");
      for (const [key, item] of Object.entries(value)) {
        if (key === "operations")
          manifestLines.push(
            "  operations:",
            ...item.map((op) => `    - ${JSON.stringify(op)}`),
          );
        else manifestLines.push(`  ${key}: ${scalar(item)}`);
      }
    } else manifestLines.push(`${name}: ${scalar(value)}`);
  }
  files.set("manifest.yaml", `${manifestLines.join("\n")}\n`);
  // Remove obsolete generated MCP files after a group or operation changes.
  if (!check) {
    const mcpRoot = path.join(root, "_assets/mcp");
    if (fs.existsSync(mcpRoot)) fs.rmSync(mcpRoot, { recursive: true });
  }
  for (const [file, bytes] of files) {
    const target = path.join(root, file);
    if (check) {
      if (!fs.existsSync(target) || fs.readFileSync(target, "utf8") !== bytes)
        throw new Error(`Generated file differs: ${file}`);
    } else {
      fs.mkdirSync(path.dirname(target), { recursive: true });
      fs.writeFileSync(target, bytes);
    }
  }
  return {
    upstream_operations: operations.length,
    registered_operations: registrations.length,
    mcp_tools: bindings.length,
    files: files.size,
  };
}

if (
  process.argv[1] &&
  path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)
)
  console.log(
    JSON.stringify(
      generate(pluginRoot, { check: process.argv.includes("--check") }),
    ),
  );
