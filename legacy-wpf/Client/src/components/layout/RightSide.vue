<script setup lang="ts">
import useStore, {HomeCardType} from '@/stores'
import {computed} from 'vue'

const store = useStore()
const currentComponent = computed(
  () =>
    HomeCardType.find((item) => item.num === store.SwitchPages)?.page ??
    HomeCardType[0]!.page,
)
</script>

<template>
  <div class="rightSide relative">
    <transition name="page-fade" mode="out-in">
      <Suspense>
        <template #default>
          <component :is="currentComponent" :key="store.SwitchPages" />
        </template>
        <template #fallback>
          <div class="absolute inset-0 flex items-center justify-center bg-page">
            <div class="flex flex-col items-center gap-3">
              <svg
                class="animate-spin h-8 w-8 text-purple-500"
                xmlns="http://www.w3.org/2000/svg"
                fill="none"
                viewBox="0 0 24 24"
              >
                <circle
                  class="opacity-25"
                  cx="12"
                  cy="12"
                  r="10"
                  stroke="currentColor"
                  stroke-width="4"
                ></circle>
                <path
                  class="opacity-75"
                  fill="currentColor"
                  d="M4 12a8 8 0 018-8V0C5.373 0 0 5.373 0 12h4zm2 5.291A7.962 7.962 0 014 12H0c0 3.042 1.135 5.824 3 7.938l3-2.647z"
                ></path>
              </svg>
              <span class="text-sm text-gray-400">Loading Configuration...</span>
            </div>
          </div>
        </template>
      </Suspense>
    </transition>
  </div>
</template>

<style scoped>
.rightSide {
  width: 100%;
  height: 100%;
}

/* 页面切换: 只动 opacity/transform (合成层), 短时长避免拖慢交互 */
.page-fade-enter-active {
  transition: opacity 0.14s ease-out, transform 0.14s ease-out;
}
.page-fade-leave-active {
  transition: opacity 0.08s ease-in;
}
.page-fade-enter-from {
  opacity: 0;
  transform: translateY(4px);
}
.page-fade-leave-to {
  opacity: 0;
}

@media (prefers-reduced-motion: reduce) {
  .page-fade-enter-active,
  .page-fade-leave-active {
    transition: none;
  }
}
</style>
