import React, { useCallback, useEffect, useMemo, useState } from 'react';
import {
  Alert, Button, Checkbox, Descriptions, Divider, Drawer, Flex, Form,
  Grid, Input, InputNumber, Popconfirm, Radio, Select, Space, Switch,
  Table, Tabs, Tag, Tooltip, Typography,
} from 'antd';
import { message } from 'antd';
import {
  DataTable, DataTableColumnSettings, DataTableLayout, usePersistedDataTableConfiguration,
} from '@1flowbase/data-table';
import { request } from '@1flowbase/plugin-settings';

type SubjectKind = 'model_provider_instance' | 'agent_flow' | 'agent_logs';
type SubjectFilter = SubjectKind;
type RuleKind = 'builtin' | 'custom_regex';
type RuleMode = 'all_enabled' | 'selected_rules';

interface TableColumn<T extends object> {
  key: string;
  title: string;
  width: number;
  minWidth?: number;
  align?: 'left' | 'center' | 'right';
  sizing?: 'fixed' | 'fill';
  dataIndex?: keyof T;
  ellipsis?: boolean;
  mobileRole?: 'title' | 'actions';
  render?: (value: unknown, record: T, index: number) => React.ReactNode;
}
interface BuiltinDescriptor {
  builtin_code: string; category: string; placeholder_kind: string; default_enabled: boolean;
  display_name_zh: string; display_name_en: string; description_zh: string; description_en: string;
}
interface MaskingRule {
  rule_id: string; name: string; kind: RuleKind; builtin_code?: string;
  placeholder_kind: string; pattern?: string; enabled: boolean; priority: number;
}
interface SubjectBinding {
  binding_id: string; subject_kind: SubjectKind; subject_id: string; subject_name: string;
  enabled: boolean; restore_output: boolean; rule_mode: RuleMode; rule_ids: string[];
}
interface ModelInstanceSubject {
  instance_id: string; display_name: string; provider_code: string | null; protocol: string | null;
  status: string | null; enabled_model_ids: string[]; binding: SubjectBinding | null;
}
interface AgentFlowSubject {
  application_id: string; name: string; status: string | null; binding: SubjectBinding | null;
}
interface AgentLogSubject {
  subject_id: string; name: string; binding: SubjectBinding | null;
}
interface UnifiedSubjectRow {
  subject_kind: SubjectKind; subject_id: string; name: string;
  metaText: string; statusTag?: { label: string; color: string }; binding: SubjectBinding | null;
}
interface PreviewHit {
  rule_id: string; rule_name: string; placeholder_kind: string; placeholder: string;
  original_len: number; prefix_hint: string; hit_count: number;
}
interface PreviewResult {
  masked_text: string; restored_text?: string | null; hits: PreviewHit[]; total_hits: number;
}
interface LogMatch {
  rule_id: string; rule_name: string; placeholder_kind: string; placeholder: string;
  original_len: number; prefix_hint: string; hit_count: number; restored_count: number;
  masked_snippet: string;
}
interface LogEntry {
  log_id: string; workspace_id: string; flow_run_id?: string | null;
  application_id?: string | null; provider_instance_id?: string | null;
  subject_kind: SubjectKind; subject_id: string; subject_name: string;
  model_id: string; protocol: string; restore_enabled: boolean;
  hit_count: number; restored_count: number; matched_rules: LogMatch[]; created_at: string;
}
interface SyncReceipt { policy_version: number; enabled_rule_count: number; active_subject_count: number; }
interface Publication { saved: boolean; pending: boolean; revision: number; published_revision: number; error_code?: string; }
interface ApiEnvelope { success: boolean; error?: { code: string; status?: number; details?: { message?: string } }; }
interface PublicationResponse extends ApiEnvelope { publication: Publication; sync?: SyncReceipt | null; }
interface StateResponse extends PublicationResponse {
  workspace_id?: string; enabled?: boolean; allowlist?: string[];
  rules?: MaskingRule[]; builtin_catalog?: BuiltinDescriptor[]; subject_bindings?: SubjectBinding[];
}
interface SubjectsResponse extends ApiEnvelope {
  model_provider_instances?: ModelInstanceSubject[]; agent_flows?: AgentFlowSubject[]; agent_logs?: AgentLogSubject[];
}
interface LogsResponse extends ApiEnvelope { items?: LogEntry[]; next_cursor?: string | null; }
interface PreviewResponse extends ApiEnvelope {
  masked_text?: string; restored_text?: string | null; hits?: PreviewHit[]; total_hits?: number;
}
interface SettingsPageContext { ui?: { locale?: string }; workspace?: { id?: string }; }

const API_ROOT = '/api/console/managed-services/privacy-masking';
const TABULAR_NUMS: React.CSSProperties = { fontVariantNumeric: 'tabular-nums' };
const MONO_FONT = '"SFMono-Regular", Menlo, Monaco, Consolas, "Liberation Mono", monospace';
const LOG_PAGE_SIZE = 20;

const COPY = {
  zh: {
    title: '隐私脱敏',
    subtitle: '模型请求发往上游前自动替换为确定性占位符，默认开启双向还原。',
    masterLabel: '工作区总开关', enabled: '已启用', disabled: '已停用', refresh: '刷新',
    tabRules: '脱敏规则', tabSubjects: '脱敏主体', tabLogs: '脱敏日志',
    allCategories: '全部分类', catSecrets: '密钥与凭证', catPersonal: '个人隐私',
    catCrypto: '加密钱包', catNetwork: '网络地址', catCustom: '自定义正则',
    searchRulesPlaceholder: '搜索规则名称、占位符或正则表达式',
    addCustomRule: '新增自定义正则', allowlistBtn: '白名单', liveTestBtn: '在线试一试',
    colRuleName: '规则', colPlaceholder: '占位符类型', colSource: '来源与分类',
    colPriority: '优先级', colStatus: '启用', colActions: '操作',
    sourceBuiltin: '内置', sourceCustom: '自定义正则', edit: '编辑', delete: '删除',
    deleteRuleConfirm: '确定删除该自定义正则规则吗？已引用该规则的主体绑定也会同步移除。',
    columnsLabel: '列设置', resetColumnsLabel: '重置列',
    rulesSummary: (visible: number, active: number) => `共 ${visible} 条规则，已启用 ${active} 条`,
    subjectsSummary: (total: number, active: number) => `共 ${total} 项，已启用脱敏 ${active} 项`,
    logsQuietHint: '仅留存脱敏元数据与上下文摘要，不存储原始明文。',
    prevPage: '上一页', nextPage: '下一页',
    drawerCreateRule: '新增自定义正则规则', drawerEditRule: '编辑自定义正则规则',
    fieldRuleName: '规则名称', fieldRuleNamePlaceholder: '例如：内部工号 / 客户订单密钥',
    fieldPlaceholderKind: '占位符类型标识',
    fieldPlaceholderKindHelp: '仅使用大写字母、数字与下划线，最终生成格式：{{标识_8位标签}}',
    fieldPattern: '正则表达式',
    fieldPatternHelp: '采用线性时间正则引擎（无回溯风险），不支持匹配空串；如包含捕获组 (...)，仅替换第 1 捕获组。',
    fieldPriority: '匹配优先级', fieldPriorityHelp: '数值越小越优先匹配', fieldEnableNow: '保存后立即启用',
    inlineTestTitle: '保存前验证正则', inlineTestPlaceholder: '输入包含待匹配敏感信息的测试文本...',
    runDraftTest: '验证当前正则', save: '保存并同步', cancel: '取消',
    allowlistTitle: '脱敏白名单',
    allowlistDesc: '每行填写一个豁免值（不区分大小写精确匹配）。命中白名单的文本将不会被任何脱敏规则替换。',
    allowlistPlaceholder: '每行一个豁免值，例如：\nsk-demo-public-example-1234567890\nops@public.company.com',
    liveTestTitle: '在线脱敏与还原预览',
    liveTestDesc: '使用当前工作区所有已启用规则与白名单执行宿主真实引擎预览，不会产生脱敏日志。',
    fillSample: '填入综合示例', liveTestInput: '待检测文本', liveTestRestore: '模拟双向还原',
    runPreview: '运行脱敏预览', previewMaskedLabel: '脱敏后文本（发往上游模型）',
    previewRestoredLabel: '双向还原结果（返回给用户）', previewHitsTitle: '命中明细',
    previewNoHits: '未命中任何已启用规则',
    subjectModelInstances: '模型实例', subjectAgentFlows: 'Agent-Flow',
    subjectAgentLogs: 'Agent 日志采集', allSources: '全部来源', oneWay: '仅脱敏，不还原',
    agentLogsHint: '所有来源统一使用此规则。仅对今后采集的日志单向脱敏，不支持还原，不修改历史日志。',
    colSubjectName: '主体', colMaskingSwitch: '脱敏开关', colRestoreSwitch: '双向还原', colRuleScope: '生效规则',
    restoreOnTip: '开启：输出自动还原并正常入库；关闭：保留占位符脱敏入库',
    restoreOn: '双向还原', restoreOff: '脱敏入库',
    ruleScopeAll: '全部已启用规则',
    ruleScopeSelected: (n: number) => `指定 ${n} 条规则`,
    configure: '配置', unbind: '清除绑定', unbindConfirm: '确定清除该主体的脱敏绑定吗？',
    addSubject: '新建主体', pickSubject: '选择主体', allConfigured: '该类型的对象均已配置，请在列表中编辑。',
    noneAvailable: '当前工作区没有该类型的可用对象，请先创建或发布对象。',
    allStatuses: '全部状态', previewRules: '规则预览', bulk: '批量配置', searchTargets: '搜索名称或标识', noSubjectBindings: '没有匹配的对象', unconfigured: '未配置',
    bulkHint: '保存将统一设置所选对象的开关、还原和规则。', unavailableSubject: '原对象不可用',
    subjectDrawerTitle: '配置脱敏主体', fieldSubjectId: '主体 ID', fieldRuleMode: '规则适用范围',
    fieldRuleModeAll: '应用全部已启用规则', fieldRuleModeSelected: '仅应用指定规则',
    fieldSelectRules: '选择生效规则', filterSubjectKind: '主体类型', filterAll: '全部',
    filterPlaceholderKind: '占位符类型', filterFlowRunId: 'Flow Run ID',
    queryBtn: '查询', resetBtn: '重置',
    colTime: '时间', colLogSubject: '主体与模型', colRestoreMode: '还原策略',
    colCounts: '命中 / 还原', colMatchedSummary: '命中规则', detailBtn: '详情',
    logDetailTitle: '脱敏日志详情',
    logZeroPlaintextNote: '脱敏日志仅保存结构化元数据与脱敏后上下文摘要，不存储任何原始敏感明文。',
    logFieldId: '日志 ID', logFieldTime: '触发时间', logFieldSubject: '脱敏主体',
    logFieldModel: '模型与协议', logFieldFlowRun: 'Flow Run ID', logFieldRestore: '还原策略',
    logFieldTotals: '总命中 / 总还原', colMatchRule: '命中规则', colMatchPlaceholder: '占位符',
    colMatchHint: '原值长度', colMatchCounts: '命中 / 还原', colMatchSnippet: '脱敏上下文摘要',
    noData: '暂无数据',
    pendingPublication: '已保存，未生效', retryPublication: '重试发布', published: '已生效',
    syncSuccess: (v: number, r: number, s: number) => `已生效（v${v}，${r} 条规则，${s} 个主体）`,
    errorMap: {
      privacy_custom_regex_invalid: '正则表达式语法无效或超出线性引擎复杂度限制，请检查表达式。',
      privacy_custom_regex_matches_empty: '正则表达式不能匹配空字符串，请收紧匹配条件。',
      privacy_custom_regex_empty: '正则表达式不能为空。',
      privacy_custom_regex_too_long: '正则表达式超过 512 字符上限。',
      privacy_rule_limit_exceeded: '自定义正则规则数量已达到上限（128 条）。',
      privacy_allowlist_limit_exceeded: '白名单条目超过上限（256 条）。',
      builtin_rule_cannot_delete: '内置规则不支持删除，可通过开关停用。',
      privacy_rule_fields_required: '请填写完整的规则名称、占位符类型与正则表达式。',
      privacy_policy_revision_conflict: '配置已被其他操作更新，请刷新后重试。',
      privacy_agent_logs_rules_required: '请至少选择一条采集脱敏规则。',
      privacy_subject_binding_exists: '该主体已有脱敏绑定，请关闭后刷新列表。',
      privacy_masking_invalid_uuid: 'Flow Run ID 需为有效的 UUID 格式。',
      default: '操作失败，请检查配置后重试。',
    } as Record<string, string>,
  },
  en: {
    title: 'Privacy Masking',
    subtitle: 'Redact sensitive inputs into deterministic placeholders before upstream model calls, with bidirectional restoration on by default.',
    masterLabel: 'Workspace Masking', enabled: 'Enabled', disabled: 'Disabled', refresh: 'Refresh',
    tabRules: 'Masking Rules', tabSubjects: 'Masking Subjects', tabLogs: 'Masking Logs',
    allCategories: 'All Categories', catSecrets: 'Secrets & Credentials', catPersonal: 'Personal PII',
    catCrypto: 'Crypto Keys', catNetwork: 'Network', catCustom: 'Custom Regex',
    searchRulesPlaceholder: 'Search rule name, placeholder kind, or pattern',
    addCustomRule: 'Add Custom Regex', allowlistBtn: 'Allowlist', liveTestBtn: 'Live Preview',
    colRuleName: 'Rule', colPlaceholder: 'Placeholder Kind', colSource: 'Source & Category',
    colPriority: 'Priority', colStatus: 'Enabled', colActions: 'Actions',
    sourceBuiltin: 'Built-in', sourceCustom: 'Custom Regex', edit: 'Edit', delete: 'Delete',
    deleteRuleConfirm: 'Delete this custom regex rule? Any subject bindings referencing it will also be updated.',
    columnsLabel: 'Columns', resetColumnsLabel: 'Reset columns',
    rulesSummary: (visible: number, active: number) => `${visible} rules, ${active} enabled`,
    subjectsSummary: (total: number, active: number) => `${total} subject${total === 1 ? '' : 's'}, ${active} active`,
    logsQuietHint: 'Stores masked metadata and context snippets only; raw secrets are never persisted.',
    prevPage: 'Previous', nextPage: 'Next',
    drawerCreateRule: 'Create Custom Regex Rule', drawerEditRule: 'Edit Custom Regex Rule',
    fieldRuleName: 'Rule Name', fieldRuleNamePlaceholder: 'e.g. Employee ID / Internal Order Secret',
    fieldPlaceholderKind: 'Placeholder Kind',
    fieldPlaceholderKindHelp: 'Uppercase letters, digits, and underscores. Produces {{KIND_<8-char-tag>}}.',
    fieldPattern: 'Regular Expression',
    fieldPatternHelp: 'Linear-time regex engine (no ReDoS); empty matches are rejected. If a capture group (...) is present, only group 1 is replaced.',
    fieldPriority: 'Priority', fieldPriorityHelp: 'Lower number runs earlier', fieldEnableNow: 'Enable immediately',
    inlineTestTitle: 'Test Pattern Before Saving', inlineTestPlaceholder: 'Paste sample text to verify this regex...',
    runDraftTest: 'Test Regex', save: 'Save & Sync', cancel: 'Cancel',
    allowlistTitle: 'Masking Allowlist',
    allowlistDesc: 'One exact exempt value per line (case-insensitive). Allowlisted values are never masked.',
    allowlistPlaceholder: 'One value per line, e.g.:\nsk-demo-public-example-1234567890\nops@public.company.com',
    liveTestTitle: 'Live Masking & Restoration Preview',
    liveTestDesc: 'Runs the host masking engine using all currently enabled workspace rules and allowlist without writing audit logs.',
    fillSample: 'Insert Sample Text', liveTestInput: 'Sample Input', liveTestRestore: 'Simulate Bidirectional Restore',
    runPreview: 'Run Preview', previewMaskedLabel: 'Masked Payload (Sent Upstream)',
    previewRestoredLabel: 'Restored Output (Returned to User)', previewHitsTitle: 'Matched Rules',
    previewNoHits: 'No enabled rules matched',
    subjectModelInstances: 'Model Instances', subjectAgentFlows: 'Agent-Flows',
    subjectAgentLogs: 'Agent log collection', allSources: 'All sources', oneWay: 'One-way masking',
    agentLogsHint: 'One policy covers all sources. Only newly collected logs are masked. Masking is irreversible and historical logs stay unchanged.',
    colSubjectName: 'Subject', colMaskingSwitch: 'Masking', colRestoreSwitch: 'Restore Output', colRuleScope: 'Rule Scope',
    restoreOnTip: 'ON: auto-restore streams & DB persistence; OFF: keep masked placeholders in DB',
    restoreOn: 'Bidirectional', restoreOff: 'Masked Storage',
    ruleScopeAll: 'All Enabled Rules',
    ruleScopeSelected: (n: number) => `${n} Selected`,
    configure: 'Configure', unbind: 'Clear Binding', unbindConfirm: 'Remove this subject binding?',
    addSubject: 'Add Masking Subject', pickSubject: 'Select Subject', allConfigured: 'All objects of this type are configured. Edit them in the list.',
    noneAvailable: 'No available objects of this type in this workspace. Create or publish one first.',
    allStatuses: 'All statuses', previewRules: 'Rule preview', bulk: 'Configure selected', searchTargets: 'Search by name or ID', noSubjectBindings: 'No matching objects', unconfigured: 'Not configured',
    bulkHint: 'Saving replaces masking, restoration and rules for all selected objects.', unavailableSubject: 'Original target unavailable',
    subjectDrawerTitle: 'Configure Masking Subject', fieldSubjectId: 'Subject ID', fieldRuleMode: 'Rule Scope',
    fieldRuleModeAll: 'Apply all enabled rules', fieldRuleModeSelected: 'Apply selected rules only',
    fieldSelectRules: 'Select Rules', filterSubjectKind: 'Subject Kind', filterAll: 'All',
    filterPlaceholderKind: 'Placeholder Kind', filterFlowRunId: 'Flow Run ID',
    queryBtn: 'Search', resetBtn: 'Reset',
    colTime: 'Time', colLogSubject: 'Subject & Model', colRestoreMode: 'Restore Mode',
    colCounts: 'Hits / Restored', colMatchedSummary: 'Matched Rules', detailBtn: 'Details',
    logDetailTitle: 'Masking Log Details',
    logZeroPlaintextNote: 'Masking logs store structured metadata and masked context snippets only — raw secrets are never persisted.',
    logFieldId: 'Log ID', logFieldTime: 'Created At', logFieldSubject: 'Subject',
    logFieldModel: 'Model & Protocol', logFieldFlowRun: 'Flow Run ID', logFieldRestore: 'Restore Policy',
    logFieldTotals: 'Total Hits / Restored', colMatchRule: 'Rule', colMatchPlaceholder: 'Placeholder',
    colMatchHint: 'Original Length', colMatchCounts: 'Hits / Restored', colMatchSnippet: 'Masked Context Snippet',
    noData: 'No records',
    pendingPublication: 'Saved, not yet applied', retryPublication: 'Retry publication', published: 'Applied',
    syncSuccess: (v: number, r: number, s: number) => `Applied (v${v}, ${r} rules, ${s} subjects)`,
    errorMap: {
      privacy_custom_regex_invalid: 'Invalid regular expression syntax or exceeds linear-time complexity limits.',
      privacy_custom_regex_matches_empty: 'Regular expression must not match empty strings.',
      privacy_custom_regex_empty: 'Regular expression is required.',
      privacy_custom_regex_too_long: 'Regular expression exceeds the 512-character limit.',
      privacy_rule_limit_exceeded: 'Maximum custom rule limit reached (128).',
      privacy_allowlist_limit_exceeded: 'Allowlist exceeds maximum limit (256 items).',
      builtin_rule_cannot_delete: 'Built-in rules cannot be deleted; disable the toggle instead.',
      privacy_rule_fields_required: 'Rule name, placeholder kind, and pattern are required.',
      privacy_policy_revision_conflict: 'The configuration was updated. Refresh and try again.',
      privacy_agent_logs_rules_required: 'Select at least one collection rule.',
      privacy_subject_binding_exists: 'This subject already has a masking binding. Close and refresh the list.',
      privacy_masking_invalid_uuid: 'Flow Run ID must be a valid UUID.',
      default: 'Operation failed. Please check your input and try again.',
    } as Record<string, string>,
  },
};

const SAMPLE_PREVIEW_TEXT =
  '调用方密钥 sk-proj-AbCdEf1234567890GhIjKlMnOpQrStUv，数据库连接 postgres://admin:Sup3rSecr3tPwd!@db.internal:5432/prod，联系人 alice.wang@acme-corp.io，手机号 13812345678（订单号 order_id=13812345678 不应误杀），银行卡 4532-0151-1283-0366。';

function formatTimestamp(raw: string): string {
  const date = new Date(raw);
  return Number.isNaN(date.getTime()) ? raw : date.toLocaleString();
}

function agentLogSubjects(available: AgentLogSubject[] = [], saved: AgentLogSubject[] = []): AgentLogSubject[] {
  const global = saved.find(log => log.subject_id === 'all') ?? available.find(log => log.subject_id === 'all');
  return global ? [global] : [];
}

type SubjectPatch = Partial<Pick<SubjectBinding, 'enabled' | 'restore_output' | 'rule_mode' | 'rule_ids'>>;
function subjectPayload(row: UnifiedSubjectRow, patch: SubjectPatch) {
  return {
    subject_name: row.name,
    ...(!row.binding && { create_only: true, restore_output: true, rule_mode: 'all_enabled', rule_ids: [] }),
    ...patch,
    ...(row.subject_kind === 'agent_logs' && { restore_output: false }),
  };
}

function subjectRowsFor(kind: SubjectKind, models: ModelInstanceSubject[], flows: AgentFlowSubject[], logs: AgentLogSubject[],
  { unavailableSubject: unavailable, allSources }: Pick<typeof COPY.zh | typeof COPY.en, 'unavailableSubject' | 'allSources'>): UnifiedSubjectRow[] {
  if (kind === 'agent_logs') return logs.map(log => ({
    ...log, subject_kind: kind, name: log.subject_id === 'all' ? allSources : log.name,
    metaText: '',
  }));
  return kind === 'model_provider_instance' ? models.map((m) => ({
    subject_kind: kind, subject_id: m.instance_id, name: m.display_name, binding: m.binding,
    metaText: !m.provider_code ? unavailable : [m.provider_code, m.protocol].filter((part, index) =>
      part && (index === 0 || part.toLowerCase() !== m.provider_code?.toLowerCase())).join(' · '),
  })) : flows.map((f) => ({
    subject_kind: kind, subject_id: f.application_id, name: f.name, binding: f.binding,
    metaText: f.status ? f.application_id : unavailable,
    statusTag: f.status ? { label: f.status, color: f.status === 'published' ? 'green' : 'default' } : undefined,
  }));
}

export default function PrivacyMaskingSettingsPage({ ctx }: { ctx?: SettingsPageContext }) {
  const isEnglish = String(ctx?.ui?.locale ?? 'zh_Hans').toLowerCase().startsWith('en');
  const t = isEnglish ? COPY.en : COPY.zh;
  const screens = Grid.useBreakpoint();
  const isMobile = screens.md === false;
  const drawerWidth = isMobile ? '100%' : 560;

  const [activeTab, setActiveTab] = useState<'rules' | 'subjects' | 'logs'>('rules');
  const [loading, setLoading] = useState(false);
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const [errorMessage, setErrorMessage] = useState<string | null>(null);
  const [messageApi, messageHolder] = message.useMessage();
  const [publication, setPublication] = useState<Publication | null>(null);

  const [workspaceEnabled, setWorkspaceEnabled] = useState(true);
  const [allowlist, setAllowlist] = useState<string[]>([]);
  const [rules, setRules] = useState<MaskingRule[]>([]);
  const [builtinCatalog, setBuiltinCatalog] = useState<BuiltinDescriptor[]>([]);

  const [ruleCategory, setRuleCategory] = useState<string>('all');
  const [ruleSearch, setRuleSearch] = useState('');
  const [rulesPage, setRulesPage] = useState(1);
  const [rulesPageSize, setRulesPageSize] = useState(20);
  const [ruleDrawerOpen, setRuleDrawerOpen] = useState(false);
  const [editingRule, setEditingRule] = useState<MaskingRule | null>(null);
  const [ruleForm] = Form.useForm();
  const [draftTestText, setDraftTestText] = useState('');
  const [draftTestResult, setDraftTestResult] = useState<PreviewResult | null>(null);
  const [draftTestError, setDraftTestError] = useState<string | null>(null);

  const [allowlistDrawerOpen, setAllowlistDrawerOpen] = useState(false);
  const [allowlistDraft, setAllowlistDraft] = useState('');

  const [previewDrawerOpen, setPreviewDrawerOpen] = useState(false);
  const [previewText, setPreviewText] = useState(SAMPLE_PREVIEW_TEXT);
  const [previewRestore, setPreviewRestore] = useState(true);
  const [previewResult, setPreviewResult] = useState<PreviewResult | null>(null);

  const kinds = { model_provider_instance: t.subjectModelInstances, agent_flow: t.subjectAgentFlows, agent_logs: t.subjectAgentLogs };
  const [query, setQuery] = useState('');
  const [status, setStatus] = useState('all');
  const [selectedIds, setSelectedIds] = useState<string[]>([]);
  const [batch, setBatch] = useState(false);
  const [createKind, setCreateKind] = useState<SubjectFilter | null>(null);
  const [subjectFilter, setSubjectFilter] = useState<SubjectFilter>('model_provider_instance');
  const [subjectsPage, setSubjectsPage] = useState(1);
  const [subjectsPageSize, setSubjectsPageSize] = useState(20);
  const [modelInstances, setModelInstances] = useState<ModelInstanceSubject[]>([]);
  const [agentLogs, setAgentLogs] = useState<AgentLogSubject[]>([]);
  const [agentFlows, setAgentFlows] = useState<AgentFlowSubject[]>([]);
  const [subjectsLoaded, setSubjectsLoaded] = useState(false);
  const [subjectDrawer, setSubjectDrawer] = useState<UnifiedSubjectRow | null>(null);
  const [subjectForm] = Form.useForm();

  const [logs, setLogs] = useState<LogEntry[]>([]);
  const [logsNextCursor, setLogsNextCursor] = useState<string | null>(null);
  const [logCursorHistory, setLogCursorHistory] = useState<Array<string | null>>([null]);
  const [logsPageIndex, setLogsPageIndex] = useState(0);
  const [logsLoaded, setLogsLoaded] = useState(false);
  const [logFilterSubjectKind, setLogFilterSubjectKind] = useState<string>('all');
  const [logFilterPlaceholder, setLogFilterPlaceholder] = useState<string>('');
  const [logFilterFlowRunId, setLogFilterFlowRunId] = useState<string>('');
  const [detailLog, setDetailLog] = useState<LogEntry | null>(null);

  const catalogByCode = useMemo(
    () => new Map(builtinCatalog.map((item) => [item.builtin_code, item])),
    [builtinCatalog]
  );

  const explainError = useCallback((err: unknown, envelope?: ApiEnvelope): string => {
    const code = envelope?.error?.code;
    if (code && t.errorMap[code]) return t.errorMap[code];
    if (code) return `${t.errorMap.default} (${code})`;
    return err instanceof Error && err.message ? err.message : t.errorMap.default;
  }, [t]);

  const applyPublication = useCallback((next: Publication, sync?: SyncReceipt | null) => {
    setPublication(next);
    if (next.saved === true && next.pending === false && next.revision === next.published_revision) {
      void messageApi.success(sync ? t.syncSuccess(sync.policy_version, sync.enabled_rule_count, sync.active_subject_count) : t.published);
    }
  }, [messageApi, t]);

  const callApi = useCallback(async <T extends ApiEnvelope>(
    subpath: string,
    method: 'GET' | 'POST' | 'PUT' | 'DELETE' = 'GET',
    body?: unknown
  ): Promise<T> => {
    const resp = await request<T>({ path: `${API_ROOT}/${subpath}`, method, body });
    if (!resp || !resp.success) throw new Error(explainError(null, resp));
    return resp;
  }, [explainError]);

  const loadState = useCallback(async () => {
    setLoading(true); setErrorMessage(null);
    try {
      const resp = await callApi<StateResponse>('state', 'GET');
      setWorkspaceEnabled(resp.enabled ?? true);
      setAllowlist(resp.allowlist ?? []);
      setRules(resp.rules ?? []);
      setBuiltinCatalog(resp.builtin_catalog ?? []);
      setPublication(resp.publication);
    } catch (err) { setErrorMessage(explainError(err)); }
    finally { setLoading(false); }
  }, [callApi, explainError]);

  const loadSubjects = useCallback(async () => {
    setLoading(true); setErrorMessage(null);
    try {
      const [saved, available] = await Promise.all([
        callApi<SubjectsResponse>('subjects'), callApi<SubjectsResponse>('subjects?view=candidates'),
      ]);
      // The saved record wins if an object changed between the two reads.
      const models = [...available.model_provider_instances ?? [], ...saved.model_provider_instances ?? []];
      const flows = [...available.agent_flows ?? [], ...saved.agent_flows ?? []];
      setModelInstances([...new Map(models.map(m => [m.instance_id, m])).values()]);
      setAgentFlows([...new Map(flows.map(f => [f.application_id, f])).values()]);
      setAgentLogs(agentLogSubjects(available.agent_logs, saved.agent_logs));
      setSubjectsLoaded(true);
    } catch (err) { setErrorMessage(explainError(err)); }
    finally { setLoading(false); }
  }, [callApi, explainError]);

  const loadLogs = useCallback(async (cursor: string | null = null, append = false, overrides?: { subjectKind?: string; placeholder?: string; flowRunId?: string }) => {
    const subjectKind = overrides?.subjectKind ?? logFilterSubjectKind;
    const placeholder = overrides?.placeholder ?? logFilterPlaceholder;
    const flowRunId = overrides?.flowRunId ?? logFilterFlowRunId;
    setLoading(true); setErrorMessage(null);
    try {
      const resp = await callApi<LogsResponse>('logs/query', 'POST', {
        subject_kind: subjectKind === 'all' ? null : subjectKind,
        placeholder_kind: placeholder.trim() || null,
        flow_run_id: flowRunId.trim() || null,
        limit: LOG_PAGE_SIZE,
        cursor: cursor || null,
      });
      const items = resp.items ?? [];
      setLogs((prev) => (append ? [...prev, ...items] : items));
      setLogsNextCursor(resp.next_cursor ?? null);
      setLogsLoaded(true);
    } catch (err) { setErrorMessage(explainError(err)); }
    finally { setLoading(false); }
  }, [callApi, explainError, logFilterFlowRunId, logFilterPlaceholder, logFilterSubjectKind]);

  useEffect(() => { void loadState(); }, [loadState]);
  useEffect(() => {
    if (activeTab === 'subjects' && !subjectsLoaded) void loadSubjects();
    else if (activeTab === 'logs' && !logsLoaded) void loadLogs(null, false);
  }, [activeTab, loadLogs, loadSubjects, logsLoaded, subjectsLoaded]);

  useEffect(() => { setRulesPage(1); }, [ruleCategory, ruleSearch]);

  const handleRetryPublication = async () => {
    setBusyKey('publish'); setErrorMessage(null);
    try {
      const resp = await callApi<PublicationResponse>('publication/retry', 'POST', {});
      applyPublication(resp.publication, resp.sync);
    } catch (err) { setErrorMessage(explainError(err)); }
    finally { setBusyKey(null); }
  };

  const handleToggleWorkspace = async (checked: boolean) => {
    setBusyKey('workspace'); setErrorMessage(null);
    try {
      const resp = await callApi<StateResponse>('settings', 'PUT', { enabled: checked });
      setWorkspaceEnabled(resp.enabled ?? checked);
      applyPublication(resp.publication, resp.sync);
    } catch (err) { setErrorMessage(explainError(err)); }
    finally { setBusyKey(null); }
  };

  const handleToggleRule = useCallback(async (rule: MaskingRule, checked: boolean) => {
    setBusyKey(`rule:${rule.rule_id}`); setErrorMessage(null);
    try {
      const resp = await callApi<StateResponse>(`rules/${encodeURIComponent(rule.rule_id)}`, 'PUT', { enabled: checked });
      if (resp.rules) setRules(resp.rules);
      applyPublication(resp.publication, resp.sync);
    } catch (err) { setErrorMessage(explainError(err)); }
    finally { setBusyKey(null); }
  }, [applyPublication, callApi, explainError]);

  const openRuleDrawer = useCallback((rule: MaskingRule | null) => {
    setEditingRule(rule);
    ruleForm.setFieldsValue(rule
      ? { name: rule.name, placeholder_kind: rule.placeholder_kind, pattern: rule.pattern ?? '', priority: rule.priority, enabled: rule.enabled }
      : { name: '', placeholder_kind: '', pattern: '', priority: 200, enabled: true }
    );
    setDraftTestText(''); setDraftTestResult(null); setDraftTestError(null);
    setRuleDrawerOpen(true);
  }, [ruleForm]);

  const handleRunDraftRegexTest = async () => {
    const pattern = String(ruleForm.getFieldValue('pattern') ?? '').trim();
    const placeholderKind = String(ruleForm.getFieldValue('placeholder_kind') ?? '').trim() || 'CUSTOM';
    const name = String(ruleForm.getFieldValue('name') ?? '').trim() || 'Draft Regex';
    if (!pattern || !draftTestText.trim()) return;
    setBusyKey('draft-test'); setDraftTestError(null);
    try {
      const resp = await callApi<PreviewResponse>('preview', 'POST', {
        text: draftTestText, restore_output: true,
        draft_rule: { name, placeholder_kind: placeholderKind, pattern },
      });
      setDraftTestResult({ masked_text: resp.masked_text ?? '', restored_text: resp.restored_text ?? null, hits: resp.hits ?? [], total_hits: resp.total_hits ?? 0 });
    } catch (err) { setDraftTestResult(null); setDraftTestError(explainError(err)); }
    finally { setBusyKey(null); }
  };

  const handleSaveRule = async () => {
    const values = await ruleForm.validateFields();
    setBusyKey('save-rule'); setErrorMessage(null);
    try {
      const payload = { name: values.name, placeholder_kind: values.placeholder_kind, pattern: values.pattern, priority: values.priority, enabled: values.enabled };
      const resp = editingRule
        ? await callApi<StateResponse>(`rules/${encodeURIComponent(editingRule.rule_id)}`, 'PUT', payload)
        : await callApi<StateResponse>('rules', 'POST', payload);
      if (resp.rules) setRules(resp.rules);
      applyPublication(resp.publication, resp.sync);
      setRuleDrawerOpen(false);
    } catch (err) { setErrorMessage(explainError(err)); }
    finally { setBusyKey(null); }
  };

  const handleDeleteRule = useCallback(async (ruleId: string) => {
    setBusyKey(`delete:${ruleId}`); setErrorMessage(null);
    try {
      const resp = await callApi<StateResponse>(`rules/${encodeURIComponent(ruleId)}`, 'DELETE');
      if (resp.rules) setRules(resp.rules);
      applyPublication(resp.publication, resp.sync);
    } catch (err) { setErrorMessage(explainError(err)); }
    finally { setBusyKey(null); }
  }, [applyPublication, callApi, explainError]);

  const handleSaveAllowlist = async () => {
    setBusyKey('allowlist'); setErrorMessage(null);
    try {
      const entries = allowlistDraft.split(/\r?\n/).map((line) => line.trim()).filter(Boolean);
      const resp = await callApi<StateResponse>('settings', 'PUT', { allowlist: entries });
      setAllowlist(resp.allowlist ?? entries);
      applyPublication(resp.publication, resp.sync);
      setAllowlistDrawerOpen(false);
    } catch (err) { setErrorMessage(explainError(err)); }
    finally { setBusyKey(null); }
  };

  const handleRunLivePreview = async () => {
    setBusyKey('preview'); setErrorMessage(null);
    try {
      const resp = await callApi<PreviewResponse>('preview', 'POST', { text: previewText, restore_output: previewRestore });
      setPreviewResult({ masked_text: resp.masked_text ?? '', restored_text: resp.restored_text ?? null, hits: resp.hits ?? [], total_hits: resp.total_hits ?? 0 });
    } catch (err) { setErrorMessage(explainError(err)); }
    finally { setBusyKey(null); }
  };

  const updateSubjects = async (rows: UnifiedSubjectRow[], patch: SubjectPatch) => {
    setBusyKey(`subj:${rows[0].subject_kind}:${rows[0].subject_id}`);
    setErrorMessage(null);
    let saved = 0;
    try {
      for (const row of rows) {
        const resp = await callApi<PublicationResponse>(
          `subjects/${encodeURIComponent(row.subject_kind)}/${encodeURIComponent(row.subject_id)}`, 'PUT', subjectPayload(row, patch));
        saved++;
        if (saved === rows.length) applyPublication(resp.publication, resp.sync);
        else setPublication(resp.publication);
      }
      finishSave();
      await loadSubjects();
    } catch (err) {
      await loadSubjects();
      closeEditor();
      setErrorMessage(`${saved}/${rows.length} · ${rows[saved]?.name ?? ''}: ${explainError(err)}`);
    } finally { setBusyKey(null); }
  };

  const openSubjectDrawer = useCallback((row: UnifiedSubjectRow) => {
    setErrorMessage(null); setSubjectDrawer(row);
    subjectForm.setFieldsValue({
      enabled: row.binding?.enabled ?? true,
      restore_output: row.subject_kind !== 'agent_logs' && (row.binding?.restore_output ?? true),
      rule_mode: row.binding?.rule_mode ?? 'all_enabled',
      rule_ids: row.binding?.rule_ids ?? [],
    });
  }, [subjectForm]);

  const handleSaveSubjectDrawer = async () => {
    if (!subjectDrawer) return;
    const values = await subjectForm.validateFields();
    await updateSubjects(batch ? selectedModels : [subjectDrawer], {
      enabled: values.enabled, restore_output: values.restore_output, rule_mode: values.rule_mode,
      rule_ids: values.rule_mode === 'selected_rules' ? values.rule_ids ?? [] : [],
    });
  };

  const handleDeleteSubjectBinding = async (row: UnifiedSubjectRow) => {
    setBusyKey(`subj-del:${row.subject_kind}:${row.subject_id}`); setErrorMessage(null);
    try {
      const resp = await callApi<PublicationResponse>(
        `subjects/${encodeURIComponent(row.subject_kind)}/${encodeURIComponent(row.subject_id)}`,
        'DELETE'
      );
      applyPublication(resp.publication, resp.sync);
      closeEditor();
      await loadSubjects();
    } catch (err) { setErrorMessage(explainError(err)); }
    finally { setBusyKey(null); }
  };

  const ruleSourceText = useCallback((rule: MaskingRule): string => {
    if (rule.kind === 'custom_regex') return t.sourceCustom;
    const cat = rule.builtin_code ? catalogByCode.get(rule.builtin_code)?.category : undefined;
    const catLabel = cat === 'secrets' ? t.catSecrets
      : cat === 'personal' ? t.catPersonal
        : cat === 'crypto' ? t.catCrypto
          : cat === 'network' ? t.catNetwork
            : '';
    return catLabel ? `${t.sourceBuiltin} · ${catLabel}` : t.sourceBuiltin;
  }, [catalogByCode, t]);

  const ruleDisplayTitle = useCallback((rule: MaskingRule): string => {
    if (rule.kind === 'builtin' && rule.builtin_code) {
      const desc = catalogByCode.get(rule.builtin_code);
      if (desc) return isEnglish ? desc.display_name_en : desc.display_name_zh;
    }
    return rule.name;
  }, [catalogByCode, isEnglish]);

  const ruleDescription = useCallback((rule: MaskingRule): string => {
    if (rule.kind === 'builtin' && rule.builtin_code) {
      const desc = catalogByCode.get(rule.builtin_code);
      if (desc) return isEnglish ? desc.description_en : desc.description_zh;
    }
    return rule.pattern ?? '';
  }, [catalogByCode, isEnglish]);

  const filteredRules = useMemo(() => {
    const q = ruleSearch.trim().toLowerCase();
    return rules.filter((rule) => {
      if (ruleCategory !== 'all') {
        if (ruleCategory === 'custom_regex' && rule.kind !== 'custom_regex') return false;
        if (ruleCategory !== 'custom_regex') {
          const cat = rule.builtin_code ? catalogByCode.get(rule.builtin_code)?.category : null;
          if (cat !== ruleCategory) return false;
        }
      }
      if (!q) return true;
      return ruleDisplayTitle(rule).toLowerCase().includes(q)
        || rule.placeholder_kind.toLowerCase().includes(q)
        || (rule.pattern ?? '').toLowerCase().includes(q)
        || rule.rule_id.toLowerCase().includes(q);
    });
  }, [catalogByCode, ruleCategory, ruleDisplayTitle, ruleSearch, rules]);

  const pagedRules = useMemo(() => {
    if (isMobile) return filteredRules;
    const start = (rulesPage - 1) * rulesPageSize;
    return filteredRules.slice(start, start + rulesPageSize);
  }, [filteredRules, isMobile, rulesPage, rulesPageSize]);

  const enabledRulesCount = useMemo(
    () => filteredRules.filter((r) => r.enabled).length,
    [filteredRules]
  );

  const resetSelection = () => { setSubjectsPage(1); setSelectedIds([]); };
  const rows = subjectRowsFor(subjectFilter, modelInstances, agentFlows, agentLogs, t);
  const subjectRows = rows.filter(row => {
    const binding = row.binding;
    const state = !binding ? 'new' : binding.enabled ? 'on' : 'off';
    return (status === 'all' || status === state) && [row.name, row.metaText, row.subject_id]
      .some(part => part.toLowerCase().includes(query.trim().toLowerCase()));
  });
  const chosen = subjectRows.filter(row => selectedIds.includes(row.subject_id));
  const selectedModels = chosen;
  const startCreate = (kind: SubjectFilter) => {
    setCreateKind(kind); setErrorMessage(null); setSubjectDrawer(null);
  };
  const closeEditor = () => {
    setCreateKind(null);
    setErrorMessage(null); setBatch(false); setSelectedIds([]); setSubjectDrawer(null);
  };
  const subjectBusy = Boolean(busyKey?.startsWith('subj'));
  const finishSave = () => {
    if (createKind) {
      setSubjectFilter(createKind); setStatus('all'); setQuery(''); resetSelection();
    }
    closeEditor();
  };
  const objectsForCreate = !createKind ? [] : subjectRowsFor(createKind, modelInstances, agentFlows, agentLogs, t);
  const candidates = objectsForCreate.filter(row => !row.binding);
  const selectCandidate = (id: string) => {
    const row = candidates.find(item => item.subject_id === id);
    if (!row) return;
    openSubjectDrawer(row);
  };
  const currentSubjectsPage = Math.min(subjectsPage, Math.max(1, Math.ceil(subjectRows.length / subjectsPageSize)));
  const pagedSubjects = isMobile ? subjectRows : subjectRows.slice((currentSubjectsPage - 1) * subjectsPageSize, currentSubjectsPage * subjectsPageSize);

  const activeSubjectsInView = useMemo(
    () => subjectRows.filter((row) => row.binding?.enabled).length,
    [subjectRows]
  );

  const ruleColumns = useMemo<Array<TableColumn<MaskingRule>>>(() => [
    {
      key: 'name',
      title: t.colRuleName,
      width: 360,
      minWidth: 220,
      sizing: 'fill',
      mobileRole: 'title',
      render: (_value, record) => {
        const desc = ruleDescription(record);
        return (
          <div style={{ minWidth: 0, padding: '2px 0' }}>
            <Typography.Text style={{ fontWeight: 500, fontSize: 14, display: 'block', lineHeight: '22px' }}>
              {ruleDisplayTitle(record)}
            </Typography.Text>
            {desc ? (
              <Typography.Text
                type="secondary"
                ellipsis={{ tooltip: desc }}
                style={{
                  display: 'block',
                  marginTop: 4,
                  fontSize: 13,
                  lineHeight: '20px',
                  maxWidth: 460,
                  fontFamily: record.kind === 'custom_regex' ? MONO_FONT : undefined,
                }}
              >
                {desc}
              </Typography.Text>
            ) : null}
          </div>
        );
      },
    },
    {
      key: 'placeholder_kind',
      title: t.colPlaceholder,
      dataIndex: 'placeholder_kind',
      width: 175,
      minWidth: 140,
      render: (value) => (
        <Typography.Text code style={{ fontSize: 12.5, fontFamily: MONO_FONT }}>
          {`{{${String(value ?? '')}_…}}`}
        </Typography.Text>
      ),
    },
    {
      key: 'category',
      title: t.colSource,
      width: 165,
      minWidth: 130,
      render: (_value, record) => (
        <Typography.Text type="secondary" style={{ fontSize: 13 }}>
          {ruleSourceText(record)}
        </Typography.Text>
      ),
    },
    {
      key: 'priority',
      title: t.colPriority,
      dataIndex: 'priority',
      width: 96,
      minWidth: 80,
      align: 'right',
      render: (value) => (
        <Typography.Text type="secondary" style={{ ...TABULAR_NUMS, fontSize: 13 }}>
          {String(value ?? '')}
        </Typography.Text>
      ),
    },
    {
      key: 'enabled',
      title: t.colStatus,
      width: 92,
      minWidth: 80,
      align: 'center',
      render: (_value, record) => (
        <Switch
          size="small"
          checked={record.enabled}
          loading={busyKey === `rule:${record.rule_id}`}
          onChange={(checked) => void handleToggleRule(record, checked)}
        />
      ),
    },
    {
      key: 'actions',
      title: t.colActions,
      width: 118,
      minWidth: 96,
      mobileRole: 'actions',
      render: (_value, record) => (
        record.kind === 'custom_regex' ? (
          <Space size={8} style={{ whiteSpace: 'nowrap' }}>
            <Button type="link" size="small" style={{ padding: 0 }} onClick={() => openRuleDrawer(record)}>
              {t.edit}
            </Button>
            <Popconfirm title={t.deleteRuleConfirm} onConfirm={() => void handleDeleteRule(record.rule_id)}>
              <Button type="link" size="small" danger style={{ padding: 0 }} loading={busyKey === `delete:${record.rule_id}`}>
                {t.delete}
              </Button>
            </Popconfirm>
          </Space>
        ) : (
          <Typography.Text type="secondary">—</Typography.Text>
        )
      ),
    },
  ], [busyKey, handleDeleteRule, handleToggleRule, openRuleDrawer, ruleDescription, ruleDisplayTitle, ruleSourceText, t]);

  const subjectColumns: TableColumn<UnifiedSubjectRow>[] = [
    {
      key: 'name',
      title: t.colSubjectName,
      width: 320,
      minWidth: 200,
      sizing: 'fill',
      mobileRole: 'title',
      render: (_value, rec) => (
        <div style={{ minWidth: 0, padding: '2px 0' }}>
          <Flex align="center" gap={8} wrap="wrap">
            <Checkbox aria-label={rec.name} disabled={subjectBusy} checked={selectedIds.includes(rec.subject_id)}
              onChange={e => setSelectedIds(ids => e.target.checked ? [...ids, rec.subject_id] : ids.filter(id => id !== rec.subject_id))} />
            <Tooltip title={rec.subject_id}>
              <Typography.Text style={{ fontWeight: 500, fontSize: 14, lineHeight: '22px' }}>
                {rec.name}
              </Typography.Text>
            </Tooltip>
            {rec.statusTag ? (
              <Tag color={rec.statusTag.color} style={{ marginInlineEnd: 0 }}>
                {rec.statusTag.label}
              </Tag>
            ) : null}
          </Flex>
          {rec.metaText ? (
            <Typography.Text
              type="secondary"
              ellipsis={{ tooltip: rec.metaText }}
              style={{ display: 'block', marginTop: 4, fontSize: 13, lineHeight: '20px' }}
            >
              {rec.metaText}
            </Typography.Text>
          ) : null}
        </div>
      ),
    },
    {
      key: 'enabled',
      title: t.colMaskingSwitch,
      width: 112,
      minWidth: 96,
      align: 'center',
      render: (_value, rec) => (
        <Switch
          size="small"
          checked={Boolean(rec.binding?.enabled)} disabled={subjectBusy}
          loading={busyKey === `subj:${rec.subject_kind}:${rec.subject_id}`}
          onChange={enabled => {
            void updateSubjects([rec], { enabled });
          }}
        />
      ),
    },
    {
      key: 'restore_output',
      title: t.colRestoreSwitch,
      width: 175,
      minWidth: 150,
      render: (_value, rec) => {
        if (rec.subject_kind === 'agent_logs') return <Typography.Text type="secondary">{t.oneWay}</Typography.Text>;
        if (!rec.binding) return '—';
        const restoreOn = rec.binding.restore_output;
        return (
          <Space size={8} style={{ whiteSpace: 'nowrap' }}>
            <Switch
              size="small"
              disabled={subjectBusy}
              checked={restoreOn}
              loading={busyKey === `subj:${rec.subject_kind}:${rec.subject_id}`}
              onChange={(checked) => void updateSubjects([rec], { restore_output: checked })}
            />
            <Tag color={restoreOn ? 'green' : 'orange'} style={{ marginInlineEnd: 0 }}>{restoreOn ? t.restoreOn : t.restoreOff}</Tag>
          </Space>
        );
      },
    },
    {
      key: 'rule_mode',
      title: t.colRuleScope,
      width: 160,
      minWidth: 130,
      render: (_value, rec) => {
        if (!rec.binding) return t.unconfigured;
        return (
          <Typography.Text style={{ fontSize: 13 }}>
            {rec.binding.rule_mode === 'selected_rules'
              ? t.ruleScopeSelected(rec.binding.rule_ids.length)
              : t.ruleScopeAll}
          </Typography.Text>
        );
      },
    },
    {
      key: 'actions',
      title: t.colActions,
      width: 96,
      minWidth: 88,
      mobileRole: 'actions',
      render: (_value, rec) => (
        <Button type="link" size="small" style={{ padding: 0, whiteSpace: 'nowrap' }} disabled={subjectBusy} onClick={() => openSubjectDrawer(rec)}>
          {t.configure}
        </Button>
      ),
    },
  ];

  const logColumns = useMemo<Array<TableColumn<LogEntry>>>(() => [
    {
      key: 'created_at',
      title: t.colTime,
      dataIndex: 'created_at',
      width: 176,
      minWidth: 155,
      render: (value) => (
        <Typography.Text style={{ ...TABULAR_NUMS, fontSize: 13 }}>
          {formatTimestamp(String(value ?? ''))}
        </Typography.Text>
      ),
    },
    {
      key: 'subject',
      title: t.colLogSubject,
      width: 280,
      minWidth: 200,
      sizing: 'fill',
      mobileRole: 'title',
      render: (_value, rec) => (
        <div style={{ minWidth: 0, padding: '2px 0' }}>
          <Flex align="center" gap={8} wrap="wrap">
            <Typography.Text style={{ fontWeight: 500, fontSize: 14, lineHeight: '22px' }}>
              {rec.subject_name}
            </Typography.Text>
            <Typography.Text type="secondary" style={{ fontSize: 12 }}>
              {kinds[rec.subject_kind]}
            </Typography.Text>
          </Flex>
          <Typography.Text type="secondary" ellipsis style={{ display: 'block', marginTop: 4, fontSize: 13, lineHeight: '20px' }}>
            {rec.model_id} · {rec.protocol}
          </Typography.Text>
        </div>
      ),
    },
    {
      key: 'restore_enabled',
      title: t.colRestoreMode,
      dataIndex: 'restore_enabled',
      width: 124,
      minWidth: 110,
      render: (value) => (
        <Tag color={value ? 'green' : 'orange'} style={{ marginInlineEnd: 0 }}>
          {value ? t.restoreOn : t.restoreOff}
        </Tag>
      ),
    },
    {
      key: 'counts',
      title: t.colCounts,
      width: 112,
      minWidth: 96,
      align: 'right',
      render: (_value, rec) => (
        <Typography.Text style={{ ...TABULAR_NUMS, fontSize: 13 }}>
          {rec.hit_count} / {rec.restored_count}
        </Typography.Text>
      ),
    },
    {
      key: 'matched_rules',
      title: t.colMatchedSummary,
      width: 210,
      minWidth: 150,
      render: (_value, rec) => {
        if (rec.matched_rules.length === 0) return <Typography.Text type="secondary">—</Typography.Text>;
        return (
          <Space size={4} wrap>
            {rec.matched_rules.slice(0, 3).map((m) => (
              <Tag key={`${m.rule_id}:${m.placeholder}`} style={{ marginInlineEnd: 0 }}>{m.placeholder_kind}</Tag>
            ))}
            {rec.matched_rules.length > 3 ? (
              <Typography.Text type="secondary" style={{ ...TABULAR_NUMS, fontSize: 12 }}>
                +{rec.matched_rules.length - 3}
              </Typography.Text>
            ) : null}
          </Space>
        );
      },
    },
    {
      key: 'actions',
      title: t.colActions,
      width: 88,
      minWidth: 80,
      mobileRole: 'actions',
      render: (_value, rec) => (
        <Button type="link" size="small" style={{ padding: 0, whiteSpace: 'nowrap' }} onClick={() => setDetailLog(rec)}>
          {t.detailBtn}
        </Button>
      ),
    },
  ], [t]);

  const rulesTableConfig = usePersistedDataTableConfiguration({
    columns: ruleColumns,
    storageKey: '1flowbase.privacy_masking.rules.columns.v1',
  });
  const subjectsTableConfig = usePersistedDataTableConfiguration({
    columns: subjectColumns,
    storageKey: '1flowbase.privacy_masking.subjects.columns.v1',
  });
  const logsTableConfig = usePersistedDataTableConfiguration({
    columns: logColumns,
    storageKey: '1flowbase.privacy_masking.logs.columns.v1',
  });

  const handleQueryLogs = () => {
    setLogCursorHistory([null]);
    setLogsPageIndex(0);
    void loadLogs(null, false);
  };

  const handleResetLogs = () => {
    setLogFilterSubjectKind('all');
    setLogFilterPlaceholder('');
    setLogFilterFlowRunId('');
    setLogCursorHistory([null]);
    setLogsPageIndex(0);
    void loadLogs(null, false, { subjectKind: 'all', placeholder: '', flowRunId: '' });
  };

  const handleLogsNextPage = () => {
    if (!logsNextCursor || loading) return;
    const nextIndex = logsPageIndex + 1;
    setLogCursorHistory((prev) => {
      const copy = prev.slice(0, nextIndex);
      copy.push(logsNextCursor);
      return copy;
    });
    setLogsPageIndex(nextIndex);
    void loadLogs(logsNextCursor, false);
  };

  const handleLogsPreviousPage = () => {
    if (logsPageIndex <= 0 || loading) return;
    const prevIndex = logsPageIndex - 1;
    setLogsPageIndex(prevIndex);
    void loadLogs(logCursorHistory[prevIndex] ?? null, false);
  };

  const watchRuleMode = Form.useWatch('rule_mode', subjectForm);
  const hasRuleFilters = ruleCategory !== 'all' || ruleSearch.trim().length > 0;

  return (
    <section
      data-testid="privacy-masking-settings"
      style={{
        width: '100%',
        minWidth: 0,
        padding: isMobile ? 16 : '20px 24px',
        boxSizing: 'border-box',
      }}
    >
      {messageHolder}
      <Flex
        justify="space-between"
        align={isMobile ? 'flex-start' : 'center'}
        vertical={isMobile}
        gap={16}
        style={{ marginBottom: 20 }}
      >
        <div style={{ minWidth: 0 }}>
          <Typography.Title level={4} style={{ margin: 0, fontSize: 20, fontWeight: 600, lineHeight: '28px' }}>
            {t.title}
          </Typography.Title>
          <Typography.Text
            type="secondary"
            style={{ display: 'block', marginTop: 4, fontSize: 14, maxWidth: '65ch', lineHeight: '22px' }}
          >
            {t.subtitle}
          </Typography.Text>
        </div>
        <Space size={12} wrap>
          <Space size={8}>
            <Typography.Text type="secondary" style={{ fontSize: 13 }}>{t.masterLabel}</Typography.Text>
            <Switch
              data-testid="privacy-workspace-switch"
              checked={workspaceEnabled}
              loading={busyKey === 'workspace'}
              onChange={(checked) => void handleToggleWorkspace(checked)}
              checkedChildren={t.enabled}
              unCheckedChildren={t.disabled}
            />
          </Space>
          {publication?.pending ? (
            <Space size={8}>
              <Typography.Text role="status" type="secondary">{t.pendingPublication}</Typography.Text>
              <Button
                size="small"
                disabled={busyKey !== null && busyKey !== 'publish'}
                loading={busyKey === 'publish'}
                onClick={() => void handleRetryPublication()}
              >
                {t.retryPublication}
              </Button>
            </Space>
          ) : publication?.saved && publication.revision === publication.published_revision ? <Tag color="green">{t.published}</Tag> : null}
          <Button
            loading={loading}
            onClick={() => {
              void loadState();
              if (activeTab === 'subjects') void loadSubjects();
              if (activeTab === 'logs') handleQueryLogs();
            }}
          >
            {t.refresh}
          </Button>
        </Space>
      </Flex>

      {errorMessage && !createKind && !subjectDrawer ? (
        <Alert type="error" showIcon closable onClose={() => setErrorMessage(null)} title={errorMessage} style={{ marginBottom: 16 }} />
      ) : null}

      <Tabs
        activeKey={activeTab}
        tabBarStyle={{ marginBottom: 20 }}
        onChange={(key) => setActiveTab(key as 'rules' | 'subjects' | 'logs')}
        items={[
          {
            key: 'rules',
            label: t.tabRules,
            children: (
              <div data-testid="privacy-tab-rules">
                <DataTableLayout
                  filters={
                    <Flex justify="space-between" align={isMobile ? 'stretch' : 'center'} vertical={isMobile} gap={12} wrap="wrap">
                      <Space size={12} wrap style={{ flex: 1 }}>
                        <Select
                          value={ruleCategory}
                          onChange={setRuleCategory}
                          style={{ width: isMobile ? '100%' : 176 }}
                          options={[
                            { value: 'all', label: t.allCategories },
                            { value: 'secrets', label: t.catSecrets },
                            { value: 'personal', label: t.catPersonal },
                            { value: 'crypto', label: t.catCrypto },
                            { value: 'network', label: t.catNetwork },
                            { value: 'custom_regex', label: t.catCustom },
                          ]}
                        />
                        <Input.Search
                          allowClear
                          value={ruleSearch}
                          onChange={(e) => setRuleSearch(e.target.value)}
                          placeholder={t.searchRulesPlaceholder}
                          style={{ width: isMobile ? '100%' : 300 }}
                        />
                      </Space>
                      {hasRuleFilters ? (
                        <Button onClick={() => { setRuleCategory('all'); setRuleSearch(''); }}>
                          {t.resetBtn}
                        </Button>
                      ) : null}
                    </Flex>
                  }
                >
                  <DataTable
                    columns={ruleColumns}
                    configuration={rulesTableConfig}
                    rowKey="rule_id"
                    dataSource={pagedRules}
                    loading={loading}
                    emptyText={t.noData}
                    page={rulesPage}
                    pageSize={rulesPageSize}
                    total={filteredRules.length}
                    pageSizeOptions={[10, 20, 50]}
                    onPageChange={(nextPage: number, nextSize: number) => {
                      setRulesPage(nextPage);
                      setRulesPageSize(nextSize);
                    }}
                    mobileList={isMobile ? {
                      scrollMode: 'page',
                      resetKey: `rules:${ruleCategory}:${ruleSearch}`,
                      hasMore: false,
                      loading,
                      failed: Boolean(errorMessage),
                      onLoadMore: async () => {},
                    } : undefined}
                    toolbar={
                      <Flex justify="space-between" align={isMobile ? 'stretch' : 'center'} vertical={isMobile} gap={12} style={{ width: '100%' }}>
                        <Typography.Text type="secondary" style={{ ...TABULAR_NUMS, fontSize: 13 }}>
                          {t.rulesSummary(filteredRules.length, enabledRulesCount)}
                        </Typography.Text>
                        <Space size={8} wrap>
                          <Button onClick={() => { setAllowlistDraft(allowlist.join('\n')); setAllowlistDrawerOpen(true); }}>
                            {allowlist.length > 0 ? `${t.allowlistBtn} (${allowlist.length})` : t.allowlistBtn}
                          </Button>
                          <Button data-testid="privacy-open-preview-btn" onClick={() => { setPreviewResult(null); setPreviewDrawerOpen(true); }}>
                            {t.liveTestBtn}
                          </Button>
                          <DataTableColumnSettings
                            columns={ruleColumns}
                            configuration={rulesTableConfig}
                            ariaLabel={t.columnsLabel}
                            placeholder={t.columnsLabel}
                            resetLabel={t.resetColumnsLabel}
                          />
                          <Button type="primary" data-testid="privacy-add-rule-btn" onClick={() => openRuleDrawer(null)}>
                            {t.addCustomRule}
                          </Button>
                        </Space>
                      </Flex>
                    }
                  />
                </DataTableLayout>
              </div>
            ),
          },
          {
            key: 'subjects',
            label: t.tabSubjects,
            children: (
              <div data-testid="privacy-tab-subjects">
                <Flex wrap gap={6} style={{ marginBottom: 12 }} aria-label={t.filterSubjectKind}>
                  {Object.entries(kinds).map(([kind, label]) => (
                    <Button key={kind} aria-pressed={subjectFilter === kind} type={subjectFilter === kind ? 'primary' : 'default'}
                      onClick={() => { setSubjectFilter(kind as SubjectFilter); setQuery(''); setStatus('all'); resetSelection(); }}>
                      {label}
                    </Button>
                  ))}
                </Flex>
                {subjectFilter === 'agent_logs' && <Alert type="info" showIcon title={t.agentLogsHint} style={{ marginBottom: 12 }} />}
                <DataTableLayout>
                  <DataTable
                    columns={subjectColumns}
                    configuration={subjectsTableConfig}
                    rowKey={(rec: UnifiedSubjectRow) => `${rec.subject_kind}:${rec.subject_id}`}
                    dataSource={pagedSubjects}
                    loading={loading}
                    emptyText={t.noSubjectBindings}
                    page={currentSubjectsPage}
                    pageSize={subjectsPageSize}
                    total={subjectRows.length}
                    pageSizeOptions={[10, 20, 50]}
                    onPageChange={(nextPage: number, nextSize: number) => {
                      setSubjectsPage(nextPage);
                      setSubjectsPageSize(nextSize);
                    }}
                    mobileList={isMobile ? {
                      scrollMode: 'page',
                      resetKey: `subjects:${subjectFilter}:${status}:${query}`,
                      hasMore: false,
                      loading,
                      failed: Boolean(errorMessage),
                      onLoadMore: async () => {},
                    } : undefined}
                    toolbar={
                      <Flex justify="space-between" align="center" gap={12} wrap="wrap" style={{ width: '100%' }}>
                        <Typography.Text type="secondary" style={{ ...TABULAR_NUMS, fontSize: 13 }}>
                          {t.subjectsSummary(subjectRows.length, activeSubjectsInView)}
                        </Typography.Text>
                        <Flex gap={8} wrap align="center" style={{ maxWidth: '100%' }}>
                          <Input allowClear placeholder={t.searchTargets} value={query} style={{ width: isMobile ? '100%' : 220 }}
                            onChange={e => { setQuery(e.target.value); resetSelection(); }} />
                          <Select aria-label={t.allStatuses} value={status} style={{ width: 140 }} onChange={value => { setStatus(value); resetSelection(); }}
                            options={[{value:'all', label:t.allStatuses}, {value:'on', label:t.enabled}, {value:'off', label:t.disabled}, {value:'new', label:t.unconfigured}]} />
                          {chosen.length > 0 && <Button type="primary" disabled={subjectBusy} onClick={() => {
                            setBatch(true);
                            openSubjectDrawer({ ...selectedModels[0], binding: null });
                          }}>{t.bulk} ({chosen.length})</Button>}
                          <Button type="primary" disabled={loading || subjectBusy} onClick={() => startCreate(subjectFilter)}>{t.addSubject}</Button>
                          <Button onClick={() => setPreviewDrawerOpen(true)}>{t.previewRules}</Button>
                          <DataTableColumnSettings columns={subjectColumns} configuration={subjectsTableConfig}
                            ariaLabel={t.columnsLabel} placeholder={t.columnsLabel} resetLabel={t.resetColumnsLabel} />
                        </Flex>
                      </Flex>
                    }
                  />
                </DataTableLayout>
              </div>
            ),
          },
          {
            key: 'logs',
            label: t.tabLogs,
            children: (
              <div data-testid="privacy-tab-logs">
                <DataTableLayout
                  filters={
                    <Flex justify="space-between" align={isMobile ? 'stretch' : 'center'} vertical={isMobile} gap={12} wrap="wrap">
                      <Space size={12} wrap style={{ flex: 1 }}>
                        <Select
                          value={logFilterSubjectKind}
                          onChange={setLogFilterSubjectKind}
                          style={{ width: isMobile ? '100%' : 176 }}
                          options={[
                            { value: 'all', label: `${t.filterSubjectKind}: ${t.filterAll}` },
                            { value: 'model_provider_instance', label: t.subjectModelInstances },
                            { value: 'agent_flow', label: t.subjectAgentFlows },
                          ]}
                        />
                        <Input
                          allowClear
                          value={logFilterPlaceholder}
                          onChange={(e) => setLogFilterPlaceholder(e.target.value)}
                          placeholder={t.filterPlaceholderKind}
                          style={{ width: isMobile ? '100%' : 180 }}
                        />
                        <Input
                          allowClear
                          value={logFilterFlowRunId}
                          onChange={(e) => setLogFilterFlowRunId(e.target.value)}
                          placeholder={t.filterFlowRunId}
                          style={{ width: isMobile ? '100%' : 240 }}
                        />
                      </Space>
                      <Space size={8}>
                        <Button onClick={handleResetLogs}>{t.resetBtn}</Button>
                        <Button type="primary" loading={loading} onClick={handleQueryLogs}>{t.queryBtn}</Button>
                      </Space>
                    </Flex>
                  }
                >
                  <DataTable
                    columns={logColumns}
                    configuration={logsTableConfig}
                    rowKey="log_id"
                    dataSource={logs}
                    loading={loading}
                    emptyText={t.noData}
                    cursorPagination={{
                      currentPage: logsPageIndex + 1,
                      hasPreviousPage: logsPageIndex > 0,
                      hasNextPage: Boolean(logsNextCursor),
                      previousLabel: t.prevPage,
                      nextLabel: t.nextPage,
                      total: logs.length,
                      onPreviousPage: handleLogsPreviousPage,
                      onNextPage: handleLogsNextPage,
                    }}
                    mobileList={isMobile ? {
                      scrollMode: 'page',
                      resetKey: `logs:${logFilterSubjectKind}:${logFilterPlaceholder}:${logFilterFlowRunId}`,
                      hasMore: Boolean(logsNextCursor),
                      loading,
                      failed: Boolean(errorMessage),
                      onLoadMore: async () => {
                        if (logsNextCursor) await loadLogs(logsNextCursor, true);
                      },
                    } : undefined}
                    toolbar={
                      <Flex justify="space-between" align="center" gap={12} wrap="wrap" style={{ width: '100%' }}>
                        <Typography.Text type="secondary" style={{ fontSize: 13 }}>
                          {t.logsQuietHint}
                        </Typography.Text>
                        <DataTableColumnSettings
                          columns={logColumns}
                          configuration={logsTableConfig}
                          ariaLabel={t.columnsLabel}
                          placeholder={t.columnsLabel}
                          resetLabel={t.resetColumnsLabel}
                        />
                      </Flex>
                    }
                  />
                </DataTableLayout>
              </div>
            ),
          },
        ]}
      />

      <Drawer
        title={editingRule ? t.drawerEditRule : t.drawerCreateRule}
        open={ruleDrawerOpen}
        onClose={() => setRuleDrawerOpen(false)}
        size={drawerWidth}
        destroyOnHidden
        extra={
          <Space>
            <Button onClick={() => setRuleDrawerOpen(false)}>{t.cancel}</Button>
            <Button type="primary" data-testid="privacy-save-rule-btn" loading={busyKey === 'save-rule'} onClick={() => void handleSaveRule()}>{t.save}</Button>
          </Space>
        }
      >
        <Form form={ruleForm} layout="vertical">
          <Form.Item name="name" label={t.fieldRuleName} rules={[{ required: true, whitespace: true }]}><Input placeholder={t.fieldRuleNamePlaceholder} /></Form.Item>
          <Form.Item name="placeholder_kind" label={t.fieldPlaceholderKind} extra={t.fieldPlaceholderKindHelp} rules={[{ required: true, whitespace: true }]}><Input placeholder="EMP_ID" /></Form.Item>
          <Form.Item name="pattern" label={t.fieldPattern} extra={t.fieldPatternHelp} rules={[{ required: true, whitespace: true }]}><Input.TextArea rows={3} style={{ fontFamily: MONO_FONT }} placeholder="EMP-\d{6}" /></Form.Item>
          <Flex gap={16} wrap="wrap">
            <Form.Item name="priority" label={t.fieldPriority} extra={t.fieldPriorityHelp} style={{ width: 180 }}><InputNumber min={1} max={9999} style={{ width: '100%' }} /></Form.Item>
            <Form.Item name="enabled" label={t.fieldEnableNow} valuePropName="checked"><Switch /></Form.Item>
          </Flex>
        </Form>
        <Divider titlePlacement="start">{t.inlineTestTitle}</Divider>
        <Space orientation="vertical" style={{ width: '100%' }} size={12}>
          <Input.TextArea rows={3} value={draftTestText} onChange={(e) => setDraftTestText(e.target.value)} placeholder={t.inlineTestPlaceholder} />
          <Button loading={busyKey === 'draft-test'} onClick={() => void handleRunDraftRegexTest()}>{t.runDraftTest}</Button>
          {draftTestError ? <Alert type="error" showIcon title={draftTestError} /> : null}
          {draftTestResult ? (
            <div>
              <Typography.Text type="secondary">{t.previewMaskedLabel}</Typography.Text>
              <Typography.Paragraph code style={{ whiteSpace: 'pre-wrap', marginTop: 4, display: 'block', padding: 10 }}>{draftTestResult.masked_text}</Typography.Paragraph>
            </div>
          ) : null}
        </Space>
      </Drawer>

      <Drawer
        title={t.allowlistTitle}
        open={allowlistDrawerOpen}
        onClose={() => setAllowlistDrawerOpen(false)}
        size={drawerWidth}
        extra={
          <Space>
            <Button onClick={() => setAllowlistDrawerOpen(false)}>{t.cancel}</Button>
            <Button type="primary" loading={busyKey === 'allowlist'} onClick={() => void handleSaveAllowlist()}>{t.save}</Button>
          </Space>
        }
      >
        <Typography.Paragraph type="secondary" style={{ maxWidth: '65ch' }}>{t.allowlistDesc}</Typography.Paragraph>
        <Input.TextArea rows={10} value={allowlistDraft} onChange={(e) => setAllowlistDraft(e.target.value)} placeholder={t.allowlistPlaceholder} style={{ fontFamily: MONO_FONT }} />
      </Drawer>

      <Drawer title={t.liveTestTitle} open={previewDrawerOpen} onClose={() => setPreviewDrawerOpen(false)} size={isMobile ? '100%' : 640}>
        <Typography.Paragraph type="secondary" style={{ maxWidth: '65ch' }}>{t.liveTestDesc}</Typography.Paragraph>
        <Space orientation="vertical" style={{ width: '100%' }} size={12}>
          <Flex justify="space-between" align="center" wrap="wrap" gap={8}>
            <Typography.Text strong>{t.liveTestInput}</Typography.Text>
            <Button size="small" onClick={() => setPreviewText(SAMPLE_PREVIEW_TEXT)}>{t.fillSample}</Button>
          </Flex>
          <Input.TextArea data-testid="privacy-preview-input" rows={4} value={previewText} onChange={(e) => setPreviewText(e.target.value)} />
          <Flex justify="space-between" align="center" wrap="wrap" gap={8}>
            <Space><Switch checked={previewRestore} onChange={setPreviewRestore} /><Typography.Text>{t.liveTestRestore}</Typography.Text></Space>
            <Button type="primary" data-testid="privacy-run-preview-btn" loading={busyKey === 'preview'} onClick={() => void handleRunLivePreview()}>{t.runPreview}</Button>
          </Flex>
          {previewResult ? (
            <div data-testid="privacy-preview-output">
              <Divider titlePlacement="start">{t.previewMaskedLabel}</Divider>
              <Typography.Paragraph code style={{ whiteSpace: 'pre-wrap', display: 'block', padding: 10 }}>{previewResult.masked_text}</Typography.Paragraph>
              {previewResult.restored_text != null ? (
                <>
                  <Divider titlePlacement="start">{t.previewRestoredLabel}</Divider>
                  <Typography.Paragraph style={{ whiteSpace: 'pre-wrap', padding: 10, border: '1px solid #e8edea', borderRadius: 8 }}>{previewResult.restored_text}</Typography.Paragraph>
                </>
              ) : null}
              <Divider titlePlacement="start">{t.previewHitsTitle} ({previewResult.total_hits})</Divider>
              {previewResult.hits.length === 0 ? (
                <Typography.Text type="secondary">{t.previewNoHits}</Typography.Text>
              ) : (
                <Table<PreviewHit>
                  rowKey="placeholder"
                  size="small"
                  pagination={false}
                  dataSource={previewResult.hits}
                  columns={[
                    { title: t.colMatchRule, dataIndex: 'rule_name' },
                    { title: t.colMatchPlaceholder, dataIndex: 'placeholder', render: (v: string) => <Typography.Text code>{v}</Typography.Text> },
                    { title: t.colMatchHint, key: 'len', align: 'right', render: (_, h) => <Typography.Text type="secondary" style={TABULAR_NUMS}>{h.original_len}</Typography.Text> },
                    { title: t.colCounts, dataIndex: 'hit_count', width: 88, align: 'right', render: (v: number) => <span style={TABULAR_NUMS}>{v}</span> },
                  ]}
                />
              )}
            </div>
          ) : null}
        </Space>
      </Drawer>

      <Drawer title={createKind ? t.addSubject : batch ? `${t.bulk} (${chosen.length})` : t.subjectDrawerTitle}
        open={!!createKind || !!subjectDrawer} onClose={() => !subjectBusy && closeEditor()}
        size={drawerWidth} destroyOnHidden
        footer={<Flex align="center" gap={8} wrap="wrap" justify="end">
          {!batch && (subjectDrawer?.binding) && (
            <Popconfirm title={t.unbindConfirm} onConfirm={() => subjectDrawer && handleDeleteSubjectBinding(subjectDrawer)}>
              <Button danger disabled={subjectBusy} style={{ marginInlineEnd: 'auto' }}>{t.unbind}</Button>
            </Popconfirm>)}
          <Button disabled={subjectBusy} onClick={closeEditor}>{t.cancel}</Button>
          <Button type="primary" loading={subjectBusy} disabled={!subjectDrawer}
            onClick={() => void handleSaveSubjectDrawer()}>{t.save}</Button>
        </Flex>}>
        {errorMessage && <Alert type="error" title={errorMessage} style={{ marginBottom: 16 }} />}
        {createKind ? <Form layout="vertical" disabled={subjectBusy}>
          <Form.Item label={t.filterSubjectKind} required>
            <Radio.Group value={createKind} onChange={e => startCreate(e.target.value)}>
              <Flex wrap gap={8}>
                {Object.entries(kinds).map(([value, label]) => <Radio key={value} value={value}>{label}</Radio>)}
              </Flex>
            </Radio.Group>
          </Form.Item>
          <Form.Item label={t.pickSubject} required>
            {!candidates.length ? <Alert type="info" title={objectsForCreate.length ? t.allConfigured : t.noneAvailable} /> :
              <Select key={createKind} aria-label={t.pickSubject} placeholder={t.searchTargets}
                showSearch={{ optionFilterProp: 'label' }} value={subjectDrawer?.subject_id}
                options={candidates.map(row => ({ value: row.subject_id, label: row.subject_kind === 'agent_logs' ? row.name : `${row.name} · ${row.subject_id}` }))}
                onChange={selectCandidate} />}
          </Form.Item>
        </Form> : <Typography.Paragraph strong>{batch ? chosen.map(r => r.name).join(' · ') : subjectDrawer?.name}</Typography.Paragraph>}
        {(createKind ?? subjectDrawer?.subject_kind) === 'agent_logs'
          ? <Alert type="info" title={t.agentLogsHint} style={{ marginBottom: 16 }} />
          : batch && <Alert type="info" title={t.bulkHint} style={{ marginBottom: 16 }} />}
        {subjectDrawer && !batch && !createKind ? (
          <Descriptions size="small" column={1} style={{ marginBottom: 16 }}>
            <Descriptions.Item label={t.fieldSubjectId}>
              <Typography.Text code copyable style={{ fontSize: 12.5 }}>{subjectDrawer.subject_id}</Typography.Text>
            </Descriptions.Item>
          </Descriptions>
        ) : null}
        {subjectDrawer && <Form form={subjectForm} disabled={subjectBusy} layout="vertical">
          <Form.Item name="enabled" label={t.colMaskingSwitch} valuePropName="checked"><Switch /></Form.Item>
          {subjectDrawer.subject_kind !== 'agent_logs' && (
            <Form.Item name="restore_output" label={t.colRestoreSwitch} extra={t.restoreOnTip} valuePropName="checked"><Switch /></Form.Item>
          )}
          <Form.Item name="rule_mode" label={t.fieldRuleMode}>
            <Radio.Group>
              <Space orientation="vertical">
                <Radio value="all_enabled">{t.fieldRuleModeAll}</Radio>
                <Radio value="selected_rules">{t.fieldRuleModeSelected}</Radio>
              </Space>
            </Radio.Group>
          </Form.Item>
          {watchRuleMode === 'selected_rules' ? (
            <Form.Item name="rule_ids" label={t.fieldSelectRules}>
              <Checkbox.Group style={{ width: '100%' }}>
                <Space orientation="vertical" style={{ width: '100%' }}>
                  {rules.filter((r) => r.enabled).map((r) => (
                    <Checkbox key={r.rule_id} value={r.rule_id}>
                      <Space size={6}><span>{ruleDisplayTitle(r)}</span><Typography.Text code>{r.placeholder_kind}</Typography.Text></Space>
                    </Checkbox>
                  ))}
                </Space>
              </Checkbox.Group>
            </Form.Item>
          ) : null}
        </Form>}
      </Drawer>

      <Drawer title={t.logDetailTitle} open={Boolean(detailLog)} onClose={() => setDetailLog(null)} size={isMobile ? '100%' : 680}>
        {detailLog ? (
          <Space orientation="vertical" style={{ width: '100%' }} size={16}>
            <Alert type="info" showIcon title={t.logZeroPlaintextNote} />
            <Descriptions bordered size="small" column={1}>
              <Descriptions.Item label={t.logFieldId}>{detailLog.log_id}</Descriptions.Item>
              <Descriptions.Item label={t.logFieldTime}><span style={TABULAR_NUMS}>{formatTimestamp(detailLog.created_at)}</span></Descriptions.Item>
              <Descriptions.Item label={t.logFieldSubject}>
                <Space>
                  <Tag>{kinds[detailLog.subject_kind]}</Tag>
                  <span>{detailLog.subject_name}</span>
                  <Typography.Text type="secondary">({detailLog.subject_id})</Typography.Text>
                </Space>
              </Descriptions.Item>
              <Descriptions.Item label={t.logFieldModel}>{detailLog.model_id} · {detailLog.protocol}</Descriptions.Item>
              <Descriptions.Item label={t.logFieldFlowRun}>{detailLog.flow_run_id || '—'}</Descriptions.Item>
              <Descriptions.Item label={t.logFieldRestore}><Tag color={detailLog.restore_enabled ? 'green' : 'orange'}>{detailLog.restore_enabled ? t.restoreOn : t.restoreOff}</Tag></Descriptions.Item>
              <Descriptions.Item label={t.logFieldTotals}><span style={TABULAR_NUMS}>{detailLog.hit_count} / {detailLog.restored_count}</span></Descriptions.Item>
            </Descriptions>
            <Table<LogMatch>
              rowKey="placeholder"
              size="small"
              pagination={false}
              scroll={{ x: 'max-content' }}
              dataSource={detailLog.matched_rules}
              columns={[
                { title: t.colMatchRule, dataIndex: 'rule_name', width: 150 },
                { title: t.colMatchPlaceholder, dataIndex: 'placeholder', width: 170, render: (v: string) => <Typography.Text code>{v}</Typography.Text> },
                { title: t.colMatchHint, key: 'len', width: 92, align: 'right', render: (_, m) => <Typography.Text type="secondary" style={TABULAR_NUMS}>{m.original_len}</Typography.Text> },
                { title: t.colMatchCounts, key: 'counts', width: 96, align: 'right', render: (_, m) => <span style={TABULAR_NUMS}>{m.hit_count} / {m.restored_count}</span> },
                { title: t.colMatchSnippet, dataIndex: 'masked_snippet', render: (s: string) => <Typography.Text code style={{ wordBreak: 'break-all' }}>{s}</Typography.Text> },
              ]}
            />
          </Space>
        ) : null}
      </Drawer>
    </section>
  );
}
