/**
 * [Tree View Presentation Model & Projection Utilities]
 * 
 * 가상화/계층형 UI 렌더링을 위해 트리 상태를 평탄화된(flattened)
 * 가시 항목 목록(`VisibleTreeItem`)으로 투영하는 유틸리티 모듈입니다.
 */

import type { TreeDirectoryState, TreeNode } from '@/models/tree'
import { directParentPath } from '@/utils/canonicalPath'

/** UI에 렌더링될 플랫 트리 노드 모델 (깊이, 접근성 ARIA 속성 정보 포함) */
export interface VisibleTreeItem {
  node: TreeNode
  depth: number
  parentPath: string
  position: number
  setSize: number
}

type TreeNodes = Readonly<Record<string, TreeNode | undefined>>
type TreeDirectories = Readonly<Record<string, TreeDirectoryState | undefined>>

/** 루트 경로 및 펼침(expanded) 디렉토리 상태를 기반으로 평탄화된 렌더링 노드 리스트 생성 */
export function buildVisibleTreeItems(
  rootPath: string,
  nodesByPath: TreeNodes,
  directoriesByPath: TreeDirectories,
): VisibleTreeItem[] {
  const items: VisibleTreeItem[] = []
  appendVisibleChildren(rootPath, 1, items, nodesByPath, directoriesByPath, new Set())
  return items
}

/** 선택된 노드/포커스된 노드 컨텍스트로부터 신규 문서가 생성을 시작할 상위 폴더 경로 도출 */
export function resolveDocumentCreateParent(
  focusedPath: string | null,
  selectedPath: string | null,
  nodesByPath: TreeNodes,
  rootPath: string,
): string {
  const contextualPath = focusedPath ?? selectedPath
  const node = contextualPath ? nodesByPath[contextualPath] : undefined

  if (node?.kind === 'directory') return node.path
  if (node?.kind === 'file') return directParentPath(node.path)
  return rootPath
}

/** 재귀적으로 펼쳐진 자식 디렉토리 항목을 평탄화 배열에 수집 */
function appendVisibleChildren(
  parentPath: string,
  depth: number,
  items: VisibleTreeItem[],
  nodesByPath: TreeNodes,
  directoriesByPath: TreeDirectories,
  visitedDirectories: Set<string>,
) {
  if (visitedDirectories.has(parentPath)) return
  visitedDirectories.add(parentPath)

  const directory = directoriesByPath[parentPath]
  if (!directory) return

  const children = directory.childPaths
    .map((path) => nodesByPath[path])
    .filter((node): node is TreeNode => node !== undefined)

  children.forEach((node, index) => {
    items.push({
      node,
      depth,
      parentPath,
      position: index + 1,
      setSize: children.length,
    })

    if (node.kind === 'directory' && directoriesByPath[node.path]?.expanded) {
      appendVisibleChildren(
        node.path,
        depth + 1,
        items,
        nodesByPath,
        directoriesByPath,
        visitedDirectories,
      )
    }
  })
}

