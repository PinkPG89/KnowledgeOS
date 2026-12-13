import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'
import { createBrowserRouter } from 'react-router'
import { RouterProvider } from 'react-router/dom'

import WebWorkspace from './workspace/WebWorkspace'
import './workspace/workspace.css'

const router = createBrowserRouter([{ path: '*', Component: WebWorkspace }])
const mountPoint = document.getElementById('app')
if (!mountPoint) throw new Error('KnowledgeOS mount element is missing')

createRoot(mountPoint).render(
  <StrictMode>
    <RouterProvider router={router} />
  </StrictMode>,
)
