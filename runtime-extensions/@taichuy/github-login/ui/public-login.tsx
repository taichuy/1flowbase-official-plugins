import { GithubOutlined, ArrowLeftOutlined } from '@ant-design/icons';
import { useState } from 'react';
import { Alert, Button, Space } from 'antd';

type AuthContext = {
  inputs: { authenticator_selection_available?: boolean };
  auth: { redirectToExternalLogin(): void | Promise<void> };
  events: { emit(event: string): void };
};

// PublicAuth mirrors the selected language to html[lang]. :lang() inherits
// through the block's shadow root, including live host language changes.
function Copy({ en, zh }: { en: string; zh: string }) {
  return <><span className="github-login-en">{en}</span><span className="github-login-zh">{zh}</span></>;
}

export default function GitHubLogin({ ctx }: { ctx: AuthContext }) {
  const [pending, setPending] = useState(false);
  const [failed, setFailed] = useState(false);
  const signIn = async () => {
    setPending(true);
    setFailed(false);
    try {
      await ctx.auth.redirectToExternalLogin();
    } catch {
      setFailed(true);
    } finally {
      setPending(false);
    }
  };
  return (
    <>
      <style>{`
        .github-login-en:lang(zh), .github-login-zh:not(:lang(zh)) { display: none; }
        .github-login-sr { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); white-space: nowrap; }
      `}</style>
      <Space direction="vertical" size="middle" style={{ width: '100%' }}>
        {ctx.inputs.authenticator_selection_available ? (
          <Button type="text" disabled={pending}
            icon={<ArrowLeftOutlined aria-hidden="true" />}
            onClick={() => ctx.events.emit('authenticator_selector_requested')}>
            <span className="github-login-sr"><Copy en="Back to other sign-in methods" zh="返回其他登录方式" /></span>
          </Button>
        ) : null}
        {failed ? <Alert type="error" showIcon message={<Copy en="Could not start GitHub sign-in. Please try again." zh="无法开始 GitHub 登录，请重试。" />} /> : null}
        <Button block size="large" type="primary" icon={<GithubOutlined aria-hidden="true" />}
          loading={pending} onClick={signIn}>
          <Copy en="Sign in with GitHub" zh="使用 GitHub 登录" />
        </Button>
      </Space>
    </>
  );
}
