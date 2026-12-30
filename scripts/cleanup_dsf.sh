#!/bin/bash

# 确保脚本是以 root 权限运行（因为涉及删除系统目录和修改用户组）
if [ "$EUID" -ne 0 ]; then
  echo -e "\e[31m\e[1m错误：此清理脚本需要 root 权限。请使用 sudo 运行！\e[0m"
  exit 1
fi

echo -e "\e[36m\e[1m[DSF Cleanup] 开始清理 DataSpringFlow 全局配置与数据...\e[0m"

# 1. 删除全局数据和配置文件目录
echo "正在删除系统数据和配置文件..."
rm -rf /var/lib/dataspringflow
rm -rf /etc/dataspringflow

# 2. 清理可能残留在 /tmp 中的临时配置文件
rm -f /tmp/dsf_global_config_temp.yaml

# An existing admin, reader or auditor group can be shared with other services.
# Registry removal must never silently change external group membership.
echo "已清理 DSF 全局数据和配置，保留系统用户组及其成员。"
echo "如曾启用审计，请在卸载命令行工具前让相关用户运行 dsf revoke-audit。"
