const chinese = {
  'Allow editing in this folder?': '允许编辑此文件夹？',
  'Allow editing': '允许编辑',
  'Workspace': '工作区',
  'Pinned': '已固定',
  'Thread folder': '线程目录',
  'Suggested': '可能相关',
  'Add folder': '添加文件夹',
  'Recent outputs': '最近产物',
  'Read only': '只读',
  'Refresh folders and outputs': '刷新目录和产物',
  'Absolute path': '绝对路径',
  'Absolute folder path': '输入文件夹绝对路径',
  'Make read only': '设为只读',
  'Unpin': '取消固定',
  'Pin': '固定',
  'Hide folder': '隐藏文件夹',
  'Download': '下载',
  'This image is empty. Remove it and select it again.': '这张图片没有内容。请移除后重新选择。',
};

export function threadFileLabel(locale: string) {
  return (key: keyof typeof chinese) => locale === 'zh-CN' ? chinese[key] : key;
}
