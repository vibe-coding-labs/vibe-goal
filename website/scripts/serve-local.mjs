// 本地预览端口的唯一出处：所有脚本与文档都从这里取端口，避免各处硬编码漂移。
// 只绑 localhost（不绑 0.0.0.0），并避开常用的 Vite preview 默认端口，免得和同机别的项目撞车。
export const PORT = Number(process.env.PREVIEW_PORT ?? 4175)
export const BASE = process.env.PREVIEW_URL ?? `http://localhost:${PORT}/vibe-goal/`
