export const REPO_URL = 'https://github.com/vibe-coding-labs/vibe-goal'
export const REPO_API = 'https://api.github.com/repos/vibe-coding-labs/vibe-goal'
export const RELEASES_URL = `${REPO_URL}/releases`

/** 安装命令里的 {URL} 会被渲染成仓库地址，保证文案里没有硬编码的临时域名。 */
export function fillRepoUrl(text: string): string {
  return text.split('{URL}').join(REPO_URL)
}
