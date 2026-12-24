import { useEffect, useRef } from 'react'
import { isServed } from '../api/served'
import { backStack } from '../lib/backStack'
import { useProfile } from './profile'

let stack: ReturnType<typeof backStack> | null = null

/** For a dialog or a menu that is drawn only while it is open: Back closes it, on a phone and in a browser (the desktop window has no Back). */
export function useBackCloses(onClose: () => void): void {
  const on = useProfile() === 'phone' || isServed()
  const close = useRef(onClose)
  useEffect(() => {
    close.current = onClose
  })
  useEffect(() => {
    if (!on) return
    stack ??= backStack(window)
    return stack.open(() => close.current())
  }, [on])
}
