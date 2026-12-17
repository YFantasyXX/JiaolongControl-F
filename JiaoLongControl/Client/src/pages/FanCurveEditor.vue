<template>
  <div class="h-full overflow-y-auto text-ink p-6 no-scrollbar">
    <div class="max-w-[1300px] mx-auto space-y-6">
      <div>
        <h1 class="text-2xl font-bold tracking-wide">风扇曲线编辑器</h1>
        <p class="text-[13px] text-gray-500 mt-1">
          可视化拖动调整不同核心温度下的风扇转速，支持 CPU/GPU 独立配置与多套方案。
        </p>
      </div>

      <!-- 预设方案栏 -->
      <div class="panel-card px-4 py-3 flex flex-wrap items-center gap-2">
        <span
          v-for="p in profiles"
          :key="p.Name"
          class="profile-chip"
          :class="{ active: p.Name === activeProfileName }"
          @click="switchProfile(p.Name)"
        >
          {{ p.Name }}
          <span
            v-if="profiles.length > 1"
            class="chip-close"
            title="删除方案"
            @click.stop="removeProfile(p.Name)"
            >×</span
          >
        </span>
        <button class="tool-btn" @click="openNewProfile">＋ 新建</button>
        <button class="tool-btn" @click="profileManageVisible = true">⚙ 管理</button>

        <div class="flex-1"></div>

        <a-tooltip
          content="开启后本程序每秒按你的曲线写一次转速，接管风扇控制；关闭则完全交还原厂 EC 温控，曲线只作预览不生效。自适应学习也只在开启时采样。"
          position="top"
        >
          <span
            class="text-[11px] text-gray-500 cursor-help border-b border-dashed border-ink/20"
            >曲线接管</span
          >
        </a-tooltip>
        <a-switch
          :model-value="isServiceRunning"
          :loading="serviceLoading"
          :before-change="handleServiceToggle"
          class="switch-purple"
        />
        <button class="tool-btn" @click="resetProfileCurve">↻ 重置</button>
        <button class="save-btn" @click="handleSaveProfile">✓ 保存</button>
      </div>

      <!-- 风扇曲线合并提示: 通用设置里开了合并后, 两个风扇按较高转速统一驱动 -->
      <div v-if="fanCurveMerge" class="merge-banner">
        <span class="merge-badge">合并中</span>
        <div class="merge-text">
          <b>风扇曲线合并已开启</b>
          <span>
            CPU 与 GPU 两条曲线都会被参考，取较高的一条同时驱动两个风扇。
            所以只把某一条调低不会降噪，调高则两边一起变快。
          </span>
        </div>
        <button class="merge-btn" @click="fanCurveMerge = false">关闭合并</button>
      </div>

      <a-card class="fan-curve-card" :bordered="false" @click="closeMenu">
        <div class="header-info">
          <!-- 左侧：CPU/GPU 切换及移除设置 -->
          <div class="info-section">
            <a-space size="medium">
              <a-radio-group
                v-model="activeTab"
                type="button"
                :class="['radio-group-dark', activeTab === 'GPU' ? 'radio-gpu' : '']"
                @change="onTabChange"
              >
                <a-radio value="CPU">CPU 曲线</a-radio>
                <a-radio value="GPU">GPU 曲线</a-radio>
              </a-radio-group>
              <button
                class="text-xs font-semibold text-rose-400 border border-rose-500/20 bg-rose-500/10 hover:bg-rose-500 hover:text-white px-4 py-1.5 rounded-lg transition"
                @click="handleRemoveFanClick"
              >
                移除转速设置
              </button>
            </a-space>
          </div>
          <div class="control-section">
            <a-tag :color="isServiceRunning ? 'green' : 'gray'" bordered class="status-tag">
              <template #icon>
                <div :class="['status-dot', { active: isServiceRunning }]"></div>
              </template>
              {{ isServiceRunning ? '曲线生效中' : '原厂温控中' }}
            </a-tag>
          </div>
          <div class="help-section sub-info">
            <template v-if="adaptiveSummary.bins > 0">
              已学 {{ adaptiveSummary.bins }} 箱 · 成熟度 {{ adaptiveSummary.maturity }}%
            </template>
            <template v-else>拖拽节点调整 / 右键管理节点</template>
          </div>
        </div>
        <div class="chart-legend">
          <span class="legend-item">
            <i class="legend-swatch legend-base" :class="{ gpu: activeTab === 'GPU' }"></i>
            基础曲线
          </span>
          <span class="legend-item">
            <i class="legend-swatch legend-learned"></i>
            学习曲线
          </span>
          <span class="legend-item">
            <i class="legend-swatch legend-band"></i>
            目标温度带
          </span>
          <span class="legend-item">
            <i class="legend-swatch legend-now"></i>
            当前温度
          </span>
          <span v-if="fanCurveMerge" class="legend-item legend-warn">
            ⚠ 合并中：本曲线只参与「取较高转速」，不会单独驱动
          </span>
        </div>
        <div ref="containerRef" class="svg-container">
          <svg
            v-if="isValidRender"
            :width="width"
            :height="height"
            @mousemove="onSvgMouseMove"
            @mouseup="onDragEnd"
            @mouseleave="onSvgMouseLeave"
          >
            <defs>
              <filter id="shadow" x="-50%" y="-50%" width="200%" height="200%">
                <feDropShadow
                  dx="0"
                  dy="0"
                  stdDeviation="3"
                  :flood-color="activeTab === 'CPU' ? '#8A2BE2' : '#10B981'"
                  flood-opacity="0.8"
                />
              </filter>
              <linearGradient id="cpu-glow" x1="0" y1="0" x2="0" y2="1">
                <stop offset="0%" stop-color="#8A2BE2" stop-opacity="0.25" />
                <stop offset="100%" stop-color="#8A2BE2" stop-opacity="0.0" />
              </linearGradient>
              <linearGradient id="gpu-glow" x1="0" y1="0" x2="0" y2="1">
                <stop offset="0%" stop-color="#10B981" stop-opacity="0.25" />
                <stop offset="100%" stop-color="#10B981" stop-opacity="0.0" />
              </linearGradient>
            </defs>

            <g class="grid">
              <line
                v-for="i in 11"
                :key="'v-' + i"
                :x1="
                  safeMapX(
                    currentTempRange[0]! +
                      ((i - 1) * (currentTempRange[1]! - currentTempRange[0]!)) / 10,
                  )
                "
                :y1="padding.top"
                :x2="
                  safeMapX(
                    currentTempRange[0]! +
                      ((i - 1) * (currentTempRange[1]! - currentTempRange[0]!)) / 10,
                  )
                "
                :y2="height - padding.bottom"
                style="stroke: color-mix(in srgb, var(--color-text-main) 3%, transparent)"
                stroke-dasharray="3"
              />
              <line
                v-for="i in 11"
                :key="'h-' + i"
                :x1="padding.left"
                :y1="safeMapY(speedRange[0]! + ((i - 1) * (speedRange[1]! - speedRange[0]!)) / 10)"
                :x2="width - padding.right"
                :y2="safeMapY(speedRange[0]! + ((i - 1) * (speedRange[1]! - speedRange[0]!)) / 10)"
                style="stroke: color-mix(in srgb, var(--color-text-main) 3%, transparent)"
                stroke-dasharray="3"
              />
            </g>

            <g class="labels" style="user-select: none; pointer-events: none">
              <text
                v-for="i in 6"
                :key="'xl-' + i"
                :x="
                  safeMapX(
                    currentTempRange[0]! +
                      ((i - 1) * (currentTempRange[1]! - currentTempRange[0]!)) / 5,
                  )
                "
                :y="height - 12"
                text-anchor="middle"
                style="fill: color-mix(in srgb, var(--color-text-main) 30%, transparent)"
                font-size="9"
                font-family="monospace"
              >
                {{
                  Math.round(
                    currentTempRange[0]! +
                      ((i - 1) * (currentTempRange[1]! - currentTempRange[0]!)) / 5,
                  )
                }}°C
              </text>
              <text
                v-for="i in 6"
                :key="'yl-' + i"
                :x="padding.left - 12"
                :y="
                  safeMapY(speedRange[0]! + ((i - 1) * (speedRange[1]! - speedRange[0]!)) / 5) + 3
                "
                text-anchor="end"
                style="fill: color-mix(in srgb, var(--color-text-main) 30%, transparent)"
                font-size="9"
                font-family="monospace"
              >
                {{ Math.round(speedRange[0]! + ((i - 1) * (speedRange[1]! - speedRange[0]!)) / 5) }}
              </text>
            </g>

            <!-- 当前温度指针 -->
            <g v-if="currentTempX !== null" style="pointer-events: none">
              <line
                :x1="currentTempX"
                :y1="padding.top - 16"
                :x2="currentTempX"
                :y2="height - padding.bottom"
                stroke="#E11D48"
                stroke-width="1.5"
                stroke-dasharray="4 3"
              />
              <rect
                :x="currentTempX - 36"
                :y="padding.top - 36"
                width="72"
                height="18"
                rx="4"
                fill="#E11D48"
              />
              <text
                :x="currentTempX"
                :y="padding.top - 23"
                text-anchor="middle"
                fill="#ffffff"
                font-size="10"
                font-weight="bold"
                font-family="monospace"
              >
                当前 {{ currentTemp }}℃
              </text>
            </g>

            <!-- 自适应学习: 目标温度带 -->
            <rect
              v-if="adaptiveBand"
              :x="adaptiveBand.x"
              :y="adaptiveBand.y"
              :width="adaptiveBand.width"
              :height="adaptiveBand.height"
              fill="rgba(16, 185, 129, 0.07)"
              stroke="rgba(16, 185, 129, 0.3)"
              stroke-dasharray="4 4"
              stroke-width="1"
            />
            <polygon
              :points="polygonPoints"
              :fill="activeTab === 'CPU' ? 'url(#cpu-glow)' : 'url(#gpu-glow)'"
            />
            <polyline
              :points="polylinePoints"
              fill="none"
              :stroke="activeTab === 'CPU' ? '#8A2BE2' : '#10B981'"
              stroke-width="2.5"
              stroke-linejoin="round"
              stroke-linecap="round"
            />
            <!-- 自适应学习: 学习后的等效曲线 (画在基础曲线之上, 重合时也能看到橙色虚线) -->
            <polyline
              v-if="adaptiveLearnedPoints"
              :points="adaptiveLearnedPoints"
              fill="none"
              stroke="#F59E0B"
              stroke-width="2.2"
              stroke-dasharray="7 4"
              stroke-linejoin="round"
              stroke-linecap="round"
              opacity="0.95"
            />
            <g v-for="(p, index) in currentPoints" :key="index">
              <circle
                :cx="safeMapX(p.temp)"
                :cy="safeMapY(p.speed)"
                r="14"
                fill="transparent"
                cursor="pointer"
                @mousedown.stop="onDragStart(index, $event)"
                @contextmenu.prevent.stop="onNodeContextMenu(index, $event)"
              />
              <circle
                :cx="safeMapX(p.temp)"
                :cy="safeMapY(p.speed)"
                r="5"
                :fill="activeTab === 'CPU' ? '#8A2BE2' : '#10B981'"
                stroke="#fff"
                stroke-width="1.5"
                style="filter: url(#shadow); pointer-events: none"
              />
              <text
                v-if="draggingIndex === index"
                :x="safeMapX(p.temp)"
                :y="safeMapY(p.speed) - 15"
                text-anchor="middle"
                fill="#ffffff"
                font-size="10"
                font-weight="bold"
                font-family="monospace"
                style="pointer-events: none; text-shadow: 0 0 4px rgba(0, 0, 0, 0.8)"
              >
                {{ p.temp }}°C / {{ p.speed }} RPM
              </text>
            </g>

            <!-- 悬停读数: 竖线 + 两条曲线上的落点 -->
            <g v-if="hoverInfo" style="pointer-events: none">
              <line
                :x1="hoverInfo.x"
                :y1="padding.top"
                :x2="hoverInfo.x"
                :y2="height - padding.bottom"
                stroke="rgba(148, 163, 184, 0.5)"
                stroke-width="1"
                stroke-dasharray="2 3"
              />
              <circle
                :cx="hoverInfo.x"
                :cy="hoverInfo.baseY"
                r="4.5"
                :fill="activeTab === 'CPU' ? '#8A2BE2' : '#10B981'"
                stroke="#fff"
                stroke-width="1.5"
              />
              <circle
                v-if="hoverInfo.learnedY !== null"
                :cx="hoverInfo.x"
                :cy="hoverInfo.learnedY"
                r="4"
                fill="#F59E0B"
                stroke="#fff"
                stroke-width="1.5"
              />
            </g>
          </svg>

          <div
            v-if="hoverInfo && draggingIndex === null"
            class="chart-tooltip"
            :style="hoverTooltipStyle"
          >
            <div class="tt-title">温度：{{ hoverInfo.temp }}℃</div>
            <div class="tt-row">
              <span class="tt-label">学习曲线</span>
              <span class="tt-value tt-learned">
                {{ hoverInfo.learned === null ? '— 无学习数据' : hoverInfo.learned + ' RPM' }}
              </span>
            </div>
            <div class="tt-row">
              <span class="tt-label">基础曲线</span>
              <span class="tt-value">{{ hoverInfo.base }} RPM</span>
            </div>
            <div
              v-if="hoverInfo.delta !== null && hoverInfo.delta !== 0"
              class="tt-row tt-divider"
            >
              <span class="tt-label">学习修正</span>
              <span class="tt-value" :class="hoverInfo.delta > 0 ? 'tt-up' : 'tt-down'">
                {{ hoverInfo.delta > 0 ? '+' : '' }}{{ hoverInfo.delta }} RPM
              </span>
            </div>
          </div>

          <div v-else class="loading-state">
            <a-spin :size="20" />
            <span class="ml-2 text-xs text-gray-500">{{
              width === 0 ? '初始化编辑器视图...' : '数据失效'
            }}</span>
          </div>
        </div>
        <div
          v-if="menuVisible"
          class="context-menu"
          :class="{ armed: menuArmed }"
          :style="menuStyle"
          @click.stop
          @contextmenu.prevent
          @mousemove="menuArmed = true"
        >
          <div class="menu-item" @click="onAddNode">在此处右侧添加节点</div>
          <div
            class="menu-item border-t border-ink/[0.03]"
            :class="{ disabled: !canDelete }"
            @click="onRemoveNode"
          >
            删除当前节点
          </div>
          <div class="menu-item border-t border-ink/[0.03]" @click="openEditModal">
            编辑精确数值
          </div>
        </div>
        <a-modal
          v-model:visible="showEdit"
          title="编辑转速节点"
          :mask-closable="false"
          @ok="onEditConfirm"
        >
          <a-space
            v-if="selectedIndex !== null"
            direction="vertical"
            size="large"
            style="width: 100%"
          >
            <a-input-number
              v-model="editForm.temp"
              :min="getMinTemp(selectedIndex)"
              :max="getMaxTemp(selectedIndex)"
              style="width: 100%"
            >
              <template #prepend>温度 (°C)</template>
            </a-input-number>
            <a-input-number
              v-model="editForm.speed"
              :min="speedRange[0]"
              :max="speedRange[1]"
              style="width: 100%"
            >
              <template #prepend>转速 (RPM)</template>
            </a-input-number>
          </a-space>
        </a-modal>
      </a-card>

      <!-- ==================== 自适应学习 ==================== -->
      <div class="panel-card p-5 space-y-4">
        <div class="flex items-start justify-between gap-4">
          <div>
            <h2 class="text-[13px] font-semibold text-gray-200">自适应学习</h2>
            <p class="text-[11px] text-gray-500 leading-relaxed mt-1 max-w-[780px]">
              长时间运行后，自动微调每个温度点的目标转速，使实际温度更贴近曲线设定值。学到的偏移随时可一键重置。
            </p>
          </div>
          <a-switch v-model="adaptiveEnabled" class="switch-purple" />
        </div>

        <!-- 学习倾向 -->
        <div class="adaptive-section">
          <div class="flex items-center justify-between gap-4">
            <div>
              <div class="text-[12px] font-semibold text-gray-300">学习倾向</div>
              <div class="text-[11px] text-gray-500 mt-0.5">允许学习曲线在基础曲线上下微调。</div>
            </div>
            <a-select v-model="learnMode" size="small" style="width: 120px">
              <a-option value="cool">偏散热</a-option>
              <a-option value="balanced">均衡</a-option>
              <a-option value="quiet">偏静音</a-option>
            </a-select>
          </div>
        </div>

        <!-- 温度尖峰过滤 -->
        <div class="adaptive-section">
          <div class="flex items-center justify-between gap-4">
            <div class="flex items-start gap-3 min-w-0">
              <span class="spike-icon">
                <icon-exclamation-circle />
              </span>
              <div class="min-w-0">
                <div class="text-[12px] font-semibold text-gray-300">温度尖峰过滤</div>
                <div class="text-[11px] text-gray-500 mt-0.5 leading-relaxed">
                  忽略单次异常跳温，避免孤立跳点干扰智能温控采样和响应。
                </div>
              </div>
            </div>
            <a-switch v-model="spikeFilter" class="switch-purple shrink-0" />
          </div>
        </div>

        <!-- 曲线过渡平滑等级 -->
        <div class="adaptive-section">
          <div class="flex items-center justify-between gap-4">
            <div class="min-w-0">
              <div class="text-[12px] font-semibold text-gray-300">曲线过渡平滑等级</div>
              <div class="text-[11px] text-gray-500 mt-0.5 leading-relaxed">
                决定温度变化到转速的跟随速度。灵敏跟得快但转速变化明显，平滑则过渡柔和、略滞后。
              </div>
            </div>
            <a-select v-model="smoothLevel" size="small" style="width: 120px">
              <a-option value="low">低 · 灵敏</a-option>
              <a-option value="medium">中 · 均衡</a-option>
              <a-option value="high">高 · 平滑</a-option>
            </a-select>
          </div>
          <div class="text-[11px] text-gray-500 mt-2 leading-relaxed">
            <template v-if="smoothLevel === 'low'">当前：升温约 2 秒跟上，适合游戏帧数波动大、需要快速压温的场景。</template>
            <template v-else-if="smoothLevel === 'high'">当前：升温约 12 秒跟上，转速阶梯感最弱，适合办公/影音静音。</template>
            <template v-else>当前：升温约 4 秒跟上，兼顾压温速度与听感，日常推荐。</template>
          </div>
        </div>

        <!-- 目标温度 -->
        <div class="adaptive-section space-y-2">
          <div class="text-[12px] font-semibold text-gray-300">目标温度</div>
          <div class="text-[11px] text-gray-500">
            学习模式会尽量把稳态温度收敛到这个上限附近。调低偏散热，调高更偏静音。
          </div>
          <div class="flex items-center gap-3">
            <a-slider
              :model-value="targetTemp"
              :min="60"
              :max="95"
              :step="1"
              class="flex-1"
              @change="onTargetTempChange"
            />
            <div class="flex items-center gap-1">
              <a-input-number
                :model-value="targetTemp"
                :min="60"
                :max="95"
                :step="1"
                size="small"
                style="width: 76px"
                @change="onTargetTempChange"
              />
              <span class="text-[11px] text-gray-500">℃</span>
            </div>
          </div>
        </div>

        <!-- 学习偏移 -->
        <div class="adaptive-section space-y-2">
          <div class="flex items-center justify-between gap-3">
            <div class="text-[12px] font-semibold text-gray-300">学习偏移</div>
            <button
              :disabled="adaptiveLoading"
              class="text-[11px] font-semibold text-gray-300 hover:text-ink border border-ink/10 hover:border-ink/20 bg-ink/[0.02] hover:bg-ink/[0.05] disabled:opacity-50 px-3 py-1 rounded-lg transition"
              @click="handleResetAdaptive"
            >
              ⚙ {{ adaptiveLoading ? '重置中...' : '重置学习' }}
            </button>
          </div>
          <div class="text-[11px] text-gray-500">
            当前学习曲线相对基础曲线的主要 RPM 修正点。
          </div>
          <div
            class="text-[11px]"
            :class="learnedHasDeviation ? 'text-emerald-400/90' : 'text-amber-400/90'"
          >
            <template v-if="!adaptiveEnabled">
              自适应学习未开启，橙色虚线不会出现
            </template>
            <template v-else-if="adaptiveSummary.bins === 0">
              橙色虚线已画出、但当前与基础曲线重合 —— 尚无学习数据，需稳态持续 30 秒以上才会开始学
            </template>
            <template v-else-if="!learnedHasDeviation">
              已学 {{ adaptiveSummary.bins }} 个分箱，但修正量都小于 40 RPM，两条线基本重合
            </template>
            <template v-else>
              橙色虚线已偏离基础曲线，覆盖 {{ adaptiveSummary.bins }} 个分箱
            </template>
          </div>
          <div class="flex flex-wrap gap-2">
            <span v-for="o in learnedOffsets" :key="o.temp" class="offset-chip">
              {{ o.temp }}℃ {{ o.delta > 0 ? '+' : '' }}{{ o.delta }} RPM
            </span>
            <span v-if="learnedOffsets.length === 0" class="text-[11px] text-gray-600">
              暂无学习数据，运行一段时间后自动出现
            </span>
          </div>
        </div>

        <!-- 高级参数与状态 -->
        <div class="flex flex-wrap items-center justify-between gap-3 pt-1 text-[11px] text-gray-500">
          <div class="flex flex-wrap items-center gap-4">
            <a-tooltip
              content="学习最多能把转速抬高或压低多少。1200 = 只允许在基础曲线上 ±1200 RPM 内调整，防止学飞。"
              position="top"
            >
              <span class="cursor-help border-b border-dashed border-ink/20">
                最大修正量
                <a-input-number
                  :model-value="adaptiveForm.MaxOffsetRpm"
                  :min="0"
                  :max="3000"
                  :step="100"
                  size="mini"
                  style="width: 84px"
                  @change="onAdaptiveFieldChange('MaxOffsetRpm', $event)"
                />
                RPM
              </span>
            </a-tooltip>
            <a-tooltip
              content="安全阈值。任一核心温度达到该值，立即无视学习结果拉满转速；该时刻的样本不参与学习。"
              position="top"
            >
              <span class="cursor-help border-b border-dashed border-ink/20">
                硬保护温度
                <a-input-number
                  :model-value="adaptiveForm.HardLimitTemp"
                  :min="80"
                  :max="105"
                  :step="1"
                  size="mini"
                  style="width: 72px"
                  @change="onAdaptiveFieldChange('HardLimitTemp', $event)"
                />
                ℃
              </span>
            </a-tooltip>
          </div>
          <div
            class="font-mono cursor-help"
            title="成熟度只是样本充足度参考：每箱累计 20 个有效样本记满。它不代表学习停止 —— 只要自适应开关开着、温度处于稳态，学习会持续微调，成熟后依然会随温度环境重新校准。"
          >
            已学 {{ adaptiveSummary.bins }} 箱 · 成熟度 {{ adaptiveSummary.maturity }}% · 更新于
            {{ adaptiveSummary.updated || '—' }}
          </div>
          <div class="text-[10px] text-gray-500 leading-relaxed">
            成熟度只是样本充足度参考，不代表停止学习：开关开着时仍会持续微调，环境变了会继续校准。
          </div>
        </div>
      </div>

      <!-- ==================== THRM 双向联动 ==================== -->
      <div class="panel-card p-5 space-y-4">
        <div class="flex items-start justify-between gap-4">
          <div>
            <div class="flex items-center gap-2">
              <h2 class="text-[13px] font-semibold text-gray-200">THRM 双向联动</h2>
              <a-tag size="small" :color="thrmState?.Connected ? 'green' : 'red'" bordered>
                {{ thrmState?.Connected ? '已连接' : '未连接' }}
              </a-tag>
              <a-tag
                v-if="thrmDevicePresent && !thrmState?.Connected"
                size="small"
                color="orange"
                bordered
              >
                已检测到设备
              </a-tag>
            </div>
            <p class="text-[11px] text-gray-500 leading-relaxed mt-1 max-w-[800px]">
              与飞智 BS 系列散热器控制中心双向同步。目标温度、学习倾向、激活方案曲线自动保持一致；
              内置风扇与外置散热器按同一套策略工作。需 THRM Core 运行中且本程序以管理员身份启动。
            </p>
          </div>
          <a-switch v-model="thrmEnabled" class="switch-purple" />
        </div>

        <!-- 未检测到 THRM 设备: 引导去【系统设置】页自行开启 -->
        <div
          v-if="!thrmDevicePresent"
          class="thrm-hint flex items-center justify-between gap-3 rounded-lg px-3 py-2.5"
        >
          <div class="text-[11px] leading-relaxed">
            <div class="font-semibold">未检测到本机的 THRM 设备</div>
            <div class="text-gray-500 mt-0.5">
              程序会自动检测 THRM Core 并自动开启联动；若此处仍未识别，请到【系统设置】页手动开启。
            </div>
          </div>
          <button class="tool-btn shrink-0" @click="gotoSettings">
            前往系统设置
          </button>
        </div>

        <div class="grid grid-cols-2 md:grid-cols-4 gap-2" v-if="thrmState">
          <div class="thrm-stat">
            <span class="thrm-stat-label">散热器</span>
            <span class="thrm-stat-value">{{ thrmState.DeviceName || '—' }}</span>
          </div>
          <div class="thrm-stat">
            <span class="thrm-stat-label">CPU / GPU</span>
            <span class="thrm-stat-value">
              {{ thrmState.CpuTemp || '—' }}° / {{ thrmState.GpuTemp || '—' }}°
            </span>
          </div>
          <div class="thrm-stat">
            <span class="thrm-stat-label">散热器转速</span>
            <span class="thrm-stat-value">{{ thrmState.FanRpm || '—' }} RPM</span>
          </div>
          <div class="thrm-stat">
            <span class="thrm-stat-label">THRM 目标 / 倾向</span>
            <span class="thrm-stat-value">
              {{ thrmState.TargetTemp || '—' }}° /
              {{ { cooling: '散热', quiet: '静音', balanced: '均衡' }[thrmState.LearningBias] || thrmState.LearningBias || '—' }}
            </span>
          </div>
        </div>

        <div class="flex flex-wrap items-center gap-3 text-[11px] text-gray-500">
          <a-tooltip content="双向同步：本机目标温度 ↔ THRM 目标温度，冲突时按「冲突优先」定方向。" position="top">
            <label class="flex items-center gap-1.5 cursor-help border-b border-dashed border-ink/20">
              <a-checkbox
                :model-value="thrmForm.SyncTargetTemp"
                @change="(v: unknown) => updateThrmConfig({ SyncTargetTemp: !!v })"
              />
              目标温度
            </label>
          </a-tooltip>
          <a-tooltip content="双向同步：偏散热/均衡/偏静音 ↔ THRM 的 learningBias。" position="top">
            <label class="flex items-center gap-1.5 cursor-help border-b border-dashed border-ink/20">
              <a-checkbox
                :model-value="thrmForm.SyncLearnMode"
                @change="(v: unknown) => updateThrmConfig({ SyncLearnMode: !!v })"
              />
              学习倾向
            </label>
          </a-tooltip>
          <a-tooltip
            content="双向同步：当前激活方案的 CPU 曲线 ↔ THRM 的 fanCurve。THRM 只有一条曲线，GPU 曲线不同步；超过 5000 RPM 的点会被夹到 5000。"
            position="top"
          >
            <label class="flex items-center gap-1.5 cursor-help border-b border-dashed border-ink/20">
              <a-checkbox
                :model-value="thrmForm.SyncCurve"
                @change="(v: unknown) => updateThrmConfig({ SyncCurve: !!v })"
              />
              曲线方案
            </label>
          </a-tooltip>
          <a-tooltip
            content="勾选后：本机「曲线接管」开关一开一关，就把同样的状态推给 THRM 的智能变频开关。只往 THRM 推，不会反过来改本机。"
            position="top"
          >
            <label class="flex items-center gap-1.5 cursor-help border-b border-dashed border-ink/20">
              <a-checkbox
                :model-value="thrmForm.SyncAutoControl"
                @change="(v: unknown) => updateThrmConfig({ SyncAutoControl: !!v })"
              />
              开关状态 → THRM
            </label>
          </a-tooltip>
          <span class="ml-auto">
            冲突优先
            <a-select
              :model-value="thrmForm.PreferredSource"
              size="mini"
              style="width: 100px"
              @change="(v: unknown) => updateThrmConfig({ PreferredSource: String(v) })"
            >
              <a-option value="jiaolong">本机</a-option>
              <a-option value="thrm">THRM</a-option>
            </a-select>
          </span>
        </div>

        <div class="flex flex-wrap items-center gap-2 pt-1">
          <button class="tool-btn" :disabled="thrmBusy" @click="handleThrmAction('test')">
            🔌 测试连接
          </button>
          <button class="tool-btn" :disabled="thrmBusy" @click="handleThrmAction('push')">
            ↑ 推送到 THRM
          </button>
          <button class="tool-btn" :disabled="thrmBusy" @click="handleThrmAction('pull')">
            ↓ 从 THRM 拉取
          </button>
          <span class="text-[11px] text-gray-600 font-mono ml-auto">
            成功 {{ thrmState?.SuccessCount || 0 }} · 失败 {{ thrmState?.FailCount || 0 }}
            <template v-if="thrmState?.LastSyncUtc"> · 上次 {{ thrmState.LastSyncUtc }}</template>
          </span>
        </div>
        <div v-if="thrmState?.LastError" class="text-[11px] text-rose-400">
          {{ thrmState.LastError }}
        </div>
      </div>

      <!-- 新建方案弹窗 -->
      <a-modal
        v-model:visible="profileModalVisible"
        title="新建风扇曲线方案"
        :mask-closable="false"
        @ok="createProfile"
      >
        <a-input
          v-model="profileNameInput"
          placeholder="输入方案名称（如：静音 / 性能）"
          allow-clear
        />
        <p class="text-[11px] text-gray-500 mt-2">将复制当前曲线作为新方案的起点。</p>
      </a-modal>

      <!-- 管理方案弹窗 -->
      <a-modal v-model:visible="profileManageVisible" title="管理方案" :footer="false">
        <div class="space-y-2">
          <div
            v-for="p in profiles"
            :key="p.Name"
            class="flex items-center justify-between gap-2 px-3 py-2 rounded-lg border border-ink/10"
          >
            <template v-if="renamingProfile === p.Name">
              <a-input
                v-model="renameInput"
                size="mini"
                class="flex-1"
                allow-clear
                @press-enter="confirmRename"
              />
              <div class="flex items-center gap-2 shrink-0">
                <button
                  class="text-[11px] text-emerald-400 hover:text-emerald-300"
                  @click="confirmRename"
                >
                  保存
                </button>
                <button
                  class="text-[11px] text-gray-400 hover:text-ink"
                  @click="cancelRename"
                >
                  取消
                </button>
              </div>
            </template>
            <template v-else>
              <span class="text-[12px] truncate">{{ p.Name }}</span>
              <div class="flex items-center gap-3 shrink-0">
                <button
                  class="text-[11px] text-gray-400 hover:text-ink"
                  @click="openRename(p.Name)"
                >
                  改名
                </button>
                <button
                  v-if="profiles.length > 1"
                  class="text-[11px] text-rose-400 hover:text-rose-300"
                  @click="removeProfile(p.Name)"
                >
                  删除
                </button>
              </div>
            </template>
          </div>
          <p class="text-[11px] text-gray-500">至少保留一个方案。</p>
        </div>
      </a-modal>

      <FanSpeed></FanSpeed>
    </div>
  </div>
</template>

<script lang="ts" setup>
import {ref} from 'vue'
import FanSpeed from '@/components/common/FanSpeed.vue'
import {useFanCurveEditor} from '@/composables/useFanCurveEditor'
import useStore, {SETTINGS_PAGE_NUM} from '@/stores'

const menuArmed = ref(false)
const store = useStore()

const {
  activeTab,
  currentPoints,
  currentTempRange,
  speedRange,
  padding,
  containerRef,
  width,
  height,
  draggingIndex,
  menuVisible,
  selectedIndex,
  showEdit,
  editForm,
  isServiceRunning,
  serviceLoading,
  canDelete,
  isValidRender,
  onTabChange,
  handleServiceToggle,
  handleRemoveFanClick,
  safeMapX,
  safeMapY,
  polylinePoints,
  polygonPoints,
  onDragStart,
  onSvgMouseMove,
  onDragEnd,
  onSvgMouseLeave,
  hoverInfo,
  hoverTooltipStyle,
  menuStyle,
  openContextMenu,
  closeMenu,
  getMinTemp,
  getMaxTemp,
  onAddNode,
  onRemoveNode,
  openEditModal,
  onEditConfirm,
  adaptiveForm,
  fanCurveMerge,
  adaptiveEnabled,
  adaptiveBand,
  adaptiveLearnedPoints,
  adaptiveSummary,
  adaptiveLoading,
  onAdaptiveFieldChange,
  handleResetAdaptive,
  profiles,
  activeProfileName,
  profileModalVisible,
  profileManageVisible,
  profileNameInput,
  renamingProfile,
  renameInput,
  openRename,
  cancelRename,
  confirmRename,
  switchProfile,
  openNewProfile,
  createProfile,
  removeProfile,
  handleSaveProfile,
  resetProfileCurve,
  learnMode,
  targetTemp,
  onTargetTempChange,
  spikeFilter,
  smoothLevel,
  learnedOffsets,
  learnedBins,
  learnedHasDeviation,
  currentTemp,
  currentTempX,
  thrmState,
  thrmBusy,
  thrmForm,
  thrmEnabled,
  thrmDevicePresent,
  thrmDetecting,
  detectThrmDevice,
  updateThrmConfig,
  handleThrmAction,
} = useFanCurveEditor()

/** 跳转到【系统设置】页 (侧边栏底部固定入口) */
function gotoSettings() {
  store.setPage(SETTINGS_PAGE_NUM)
}

function onNodeContextMenu(index: number, e: MouseEvent) {
  menuArmed.value = false
  openContextMenu(index, e)
}
</script>

<style lang="scss" scoped>

.fan-curve-card {
  height: 400px;
  position: relative;
  user-select: none;
  background: var(--color-card-bg) !important;
  backdrop-filter: blur(12px);
  border: 1px solid var(--color-line-soft) !important;
  border-radius: 12px;
  box-shadow: 0 8px 32px var(--color-shadow-card);

  :deep(.arco-card-body) {
    height: 100%;
    padding: 0;
    display: flex;
    flex-direction: column;
  }
}

.header-info {
  padding: 12px 20px;
  border-bottom: 1px solid var(--color-line-soft);
  display: flex;
  justify-content: space-between;
  align-items: center;
  font-size: 12px;
  color: color-mix(in srgb, var(--color-text-main) 85%, transparent);
  height: 54px;

  .info-section {
    flex: 1.5;
    display: flex;
    align-items: center;
  }

  .control-section {
    flex: 1;
    display: flex;
    justify-content: center;
    align-items: center;

    .status-tag {
      display: flex;
      align-items: center;
      background-color: color-mix(in srgb, var(--color-text-main) 2%, transparent) !important;
      border: 1px solid var(--color-line-soft) !important;
      color: color-mix(in srgb, var(--color-text-main) 60%, transparent);
      height: 24px;
      padding: 0 8px;
    }

    .status-dot {
      width: 6px;
      height: 6px;
      border-radius: 50%;
      background-color: #86909c;
      margin-right: 6px;
      transition: all 0.3s;

      &.active {
        background-color: #00b42a;
        box-shadow: 0 0 6px #00b42a;
        animation: pulse 2s infinite;
      }
    }
  }

  .help-section {
    flex: 1;
    text-align: right;
  }

  .sub-info {
    color: color-mix(in srgb, var(--color-text-main) 40%, transparent);
  }
}

@keyframes pulse {
  0% {
    box-shadow: 0 0 0 0 rgba(0, 180, 42, 0.4);
  }
  70% {
    box-shadow: 0 0 0 4px rgba(0, 180, 42, 0);
  }
  100% {
    box-shadow: 0 0 0 0 rgba(0, 180, 42, 0);
  }
}

.svg-container {
  flex: 1;
  width: 100%;
  position: relative;
  overflow: hidden;
  background: transparent;

  .loading-state {
    width: 100%;
    height: 100%;
    display: flex;
    align-items: center;
    justify-content: center;
    color: color-mix(in srgb, var(--color-text-main) 40%, transparent);
    font-size: 13px;
  }
}

/* 风扇曲线合并提示条 */
.merge-banner {
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 10px 14px;
  margin-bottom: 10px;
  border-radius: 10px;
  border: 1px solid rgba(245, 158, 11, 0.35);
  background: linear-gradient(90deg, rgba(245, 158, 11, 0.12), rgba(245, 158, 11, 0.04));

  .merge-badge {
    flex: none;
    padding: 2px 8px;
    border-radius: 999px;
    font-size: 10px;
    font-weight: 700;
    letter-spacing: 0.04em;
    color: #1b1200;
    background: #f59e0b;
  }

  .merge-text {
    display: flex;
    flex-direction: column;
    gap: 2px;
    font-size: 11px;
    line-height: 1.55;
    color: color-mix(in srgb, var(--color-text-main) 62%, transparent);

    b {
      font-size: 12px;
      font-weight: 600;
      color: #fbbf24;
    }
  }

  .merge-btn {
    margin-left: auto;
    flex: none;
    font-size: 11px;
    font-weight: 600;
    color: color-mix(in srgb, var(--color-text-main) 75%, transparent);
    padding: 4px 10px;
    border-radius: 8px;
    border: 1px solid color-mix(in srgb, var(--color-text-main) 14%, transparent);
    background: transparent;
    transition: all 0.15s ease;

    &:hover {
      color: #fbbf24;
      border-color: rgba(245, 158, 11, 0.5);
      background: rgba(245, 158, 11, 0.1);
    }
  }
}

/* 曲线图例 */
.chart-legend {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 14px;
  padding: 0 4px 6px;
  font-size: 11px;
  color: color-mix(in srgb, var(--color-text-main) 55%, transparent);

  .legend-item {
    display: inline-flex;
    align-items: center;
    gap: 5px;
  }

  .legend-warn {
    color: #fbbf24;
    font-weight: 600;
  }

  .legend-swatch {
    display: inline-block;
    width: 16px;
    height: 0;
    border-top: 2.5px solid transparent;

    &.legend-base {
      border-top-style: solid;
      border-top-color: #8a2be2;

      &.gpu {
        border-top-color: #10b981;
      }
    }

    &.legend-learned {
      border-top-style: dashed;
      border-top-color: #f59e0b;
    }

    &.legend-band {
      height: 10px;
      width: 12px;
      border: 1px dashed rgba(16, 185, 129, 0.55);
      background: rgba(16, 185, 129, 0.12);
      border-radius: 2px;
    }

    &.legend-now {
      border-top-style: dashed;
      border-top-color: #e11d48;
    }
  }
}

/* 曲线悬停读数提示
   背景是固定深色(不跟主题), 所以文字也必须写死浅色 ——
   用 var(--color-text-main) 时浅色主题下会变成深灰/黑字, 在深底上几乎看不见 */
.chart-tooltip {
  position: absolute;
  z-index: 20;
  min-width: 172px;
  padding: 8px 10px;
  border-radius: 6px;
  background: rgba(17, 19, 25, 0.95);
  border: 1px solid rgba(255, 255, 255, 0.12);
  box-shadow: 0 8px 24px rgba(0, 0, 0, 0.45);
  pointer-events: none;

  .tt-title {
    font-size: 11px;
    font-weight: 700;
    color: #fff;
    margin-bottom: 5px;
    letter-spacing: 0.02em;
  }

  .tt-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    font-size: 11px;
    line-height: 1.7;
  }

  .tt-label {
    color: rgba(255, 255, 255, 0.55);
  }

  .tt-value {
    font-family: monospace;
    font-weight: 600;
    color: rgba(255, 255, 255, 0.9);
  }

  .tt-learned {
    color: #f59e0b;
  }

  .tt-up {
    color: #fb7185;
  }

  .tt-down {
    color: #34d399;
  }

  .tt-divider {
    margin-top: 4px;
    padding-top: 4px;
    border-top: 1px dashed rgba(255, 255, 255, 0.12);
  }
}

.context-menu {
  position: absolute;
  z-index: 999;
  background: var(--color-popover-bg);
  border-radius: 6px;
  box-shadow: 0 8px 24px var(--color-shadow-pop);
  border: 1px solid var(--color-line);
  width: 150px;
  padding: 4px 0;

  .menu-item {
    padding: 8px 16px;
    cursor: pointer;
    font-size: 12px;
    color: color-mix(in srgb, var(--color-text-main) 80%, transparent);
    transition: all 0.2s;

    &.disabled {
      color: color-mix(in srgb, var(--color-text-main) 25%, transparent);
      cursor: not-allowed;
      background: transparent !important;
    }
  }

  &.armed .menu-item:not(.disabled):hover {
    background: rgba(138, 43, 226, 0.15);
    color: #a855f7;
  }
}
:deep(.radio-group-dark.arco-radio-group-button) {
  background-color: color-mix(in srgb, var(--color-text-main) 3%, transparent) !important;
  border: 1px solid var(--color-line-soft) !important;
  border-radius: 8px !important;
  padding: 2px !important;

  .arco-radio-button {
    background-color: transparent !important;
    border: none !important;
    color: color-mix(in srgb, var(--color-text-main) 50%, transparent) !important;
    border-radius: 6px !important;
    font-weight: 500 !important;
    font-size: 11px !important;
    transition: all 0.3s !important;
    padding: 0 10px !important;
    height: 24px !important;
    line-height: 24px !important;

    &:not(.arco-radio-button-checked):hover {
      background-color: var(--color-line-soft) !important;
      color: color-mix(in srgb, var(--color-text-main) 80%, transparent) !important;
    }

    &.arco-radio-button-checked {
      background-color: var(--color-accent-purple) !important;
      color: #ffffff !important;
      box-shadow: 0 0 10px rgba(138, 43, 226, 0.3) !important;
    }
  }
}

:deep(.radio-gpu.arco-radio-group-button) {
  .arco-radio-button.arco-radio-button-checked {
    background-color: #10b981 !important;
    box-shadow: 0 0 10px rgba(16, 185, 129, 0.3) !important;
  }
}
:deep(.switch-purple.arco-switch-checked) {
  background-color: var(--color-accent-purple) !important;
}

.adaptive-field {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 8px 10px;
  border-radius: 8px;
  background: color-mix(in srgb, var(--color-text-main) 3%, transparent);
  border: 1px solid var(--color-line-soft);
}

.adaptive-label {
  font-size: 11px;
  color: color-mix(in srgb, var(--color-text-main) 55%, transparent);
  white-space: nowrap;
}

.profile-chip {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 4px 10px;
  border-radius: 999px;
  border: 1px solid var(--color-line-soft);
  background: color-mix(in srgb, var(--color-text-main) 3%, transparent);
  color: color-mix(in srgb, var(--color-text-main) 65%, transparent);
  font-size: 12px;
  cursor: pointer;
  transition: all 0.2s;

  &:hover {
    border-color: color-mix(in srgb, var(--color-accent-purple) 40%, transparent);
  }

  &.active {
    background: var(--color-accent-purple);
    border-color: var(--color-accent-purple);
    color: #fff;
    font-weight: 600;
  }
}

.chip-close {
  font-size: 14px;
  line-height: 1;
  opacity: 0.65;

  &:hover {
    opacity: 1;
  }
}

.tool-btn,
.save-btn {
  border-radius: 8px;
  padding: 4px 12px;
  font-size: 11px;
  font-weight: 600;
  transition: all 0.2s;
  white-space: nowrap;
}

.tool-btn {
  color: color-mix(in srgb, var(--color-text-main) 70%, transparent);
  border: 1px solid var(--color-line-soft);
  background: color-mix(in srgb, var(--color-text-main) 3%, transparent);

  &:hover {
    border-color: color-mix(in srgb, var(--color-accent-purple) 40%, transparent);
    color: var(--color-accent-purple);
  }
}

.save-btn {
  color: #fff;
  border: 1px solid var(--color-accent-purple);
  background: var(--color-accent-purple);

  &:hover {
    filter: brightness(1.12);
  }
}

.adaptive-section {
  padding: 12px 14px;
  border-radius: 10px;
  border: 1px solid var(--color-line-soft);
  background: color-mix(in srgb, var(--color-text-main) 2%, transparent);
}

/* 尖峰过滤的提示图标: 圆形浅底 + 警告色, 比自己画 svg 省事 */
.spike-icon {
  width: 30px;
  height: 30px;
  flex-shrink: 0;
  display: flex;
  align-items: center;
  justify-content: center;
  border-radius: 999px;
  font-size: 15px;
  color: #38bdf8;
  background: rgba(56, 189, 248, 0.12);
}

.thrm-stat {
  display: flex;
  flex-direction: column;
  gap: 3px;
  padding: 8px 10px;
  border-radius: 8px;
  background: color-mix(in srgb, var(--color-text-main) 3%, transparent);
  border: 1px solid var(--color-line-soft);
}

.thrm-stat-label {
  font-size: 10px;
  color: color-mix(in srgb, var(--color-text-main) 45%, transparent);
}

.thrm-stat-value {
  font-size: 11px;
  font-weight: 600;
  font-family: monospace;
  color: color-mix(in srgb, var(--color-text-main) 85%, transparent);
}

/* 未检测到 THRM 设备时的引导条 */
.thrm-hint {
  background: color-mix(in srgb, #f59e0b 10%, transparent);
  border: 1px solid color-mix(in srgb, #f59e0b 28%, transparent);
  color: color-mix(in srgb, var(--color-text-main) 82%, transparent);
}

.offset-chip {
  padding: 5px 12px;
  border-radius: 8px;
  border: 1px solid rgba(16, 185, 129, 0.25);
  background: rgba(16, 185, 129, 0.08);
  color: #10b981;
  font-size: 11px;
  font-family: monospace;
}

/* "编辑转速节点"弹窗的深色皮肤在 src/style.css 全局覆写:
 * Arco Modal 传送至 body 渲染, scoped 样式(:deep)命中不到 */
</style>
