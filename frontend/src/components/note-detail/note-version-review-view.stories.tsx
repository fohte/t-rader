import type { Meta, StoryObj } from '@storybook/react-vite'
import type { ComponentProps } from 'react'

import { NoteVersionReviewView } from '#components/note-detail/note-version-review-view'
import type { NoteVersion } from '#lib/api/note-version-types'

const pendingVersion: NoteVersion = {
  id: 'fake-version-a',
  note_id: 'fake-note-a',
  version_no: 4,
  title: '架空データの確認メモ',
  body_md: '変更された本文です。',
  frontmatter_json: {},
  resolved_price_references_json: {},
  warning_dispositions: [],
  graphs_json: [],
  status: 'unread',
  is_current: false,
  change_reason: null,
  created_by_kind: 'llm',
  execution_id: null,
  created_at: '2026-01-12T02:00:00Z',
  reviewed_at: null,
}

const args: ComponentProps<typeof NoteVersionReviewView> = {
  version: pendingVersion,
  pinDecisionActionsOnMobile: false,
  lineCommentCount: 0,
  isCommentsPending: false,
  reason: '',
  recentlyReviewedStatus: null,
  isApproving: false,
  isRejecting: false,
  isMakingCurrent: false,
  hasError: false,
  warningDispositionsConfirmed: false,
  onReasonChange: () => {},
  onWarningDispositionsConfirmedChange: () => {},
  onApprove: () => {},
  onReject: () => {},
  onMakeCurrent: () => {},
}

const meta = {
  title: 'NoteDetail/NoteVersionReviewView',
  component: NoteVersionReviewView,
  parameters: { layout: 'padded' },
  args,
  decorators: [
    (Story) => (
      <div className="max-w-md bg-background text-foreground">
        <Story />
      </div>
    ),
  ],
} satisfies Meta<typeof NoteVersionReviewView>

export default meta
type Story = StoryObj<typeof meta>

export const ReasonRequiredWithoutComments: Story = {
  name: 'shows the rejection reason marked as required when there are no line comments.',
}

export const WarningDispositionNeedsConfirmation: Story = {
  name: 'shows ignored warning reasons and disables approval until they are confirmed.',
  args: {
    version: {
      ...pendingVersion,
      body_md: '架空の値 42% を確認します。',
      warning_dispositions: [
        {
          warning_id: 'price:42%25:1',
          value: '42%',
          location: { kind: 'body', start: 13, end: 16 },
          reason: '架空の計算例として記載したため',
        },
      ],
    },
  },
}

export const MobileDecisionActions: Story = {
  tags: ['desktop-only'],
  name: 'pins the decision actions to the bottom on a narrow screen.',
  args: { pinDecisionActionsOnMobile: true },
  globals: { viewport: { value: 'mobileNoteVersionReview' } },
  parameters: {
    viewport: {
      options: {
        mobileNoteVersionReview: {
          name: 'Mobile note version review',
          styles: { width: '390px', height: '700px' },
          type: 'mobile',
        },
      },
    },
    screenshot: {
      viewport: { width: 390, height: 700 },
    },
  },
}

export const CommentAllowsEmptyReason: Story = {
  name: 'shows the rejection reason marked as optional when the review has a line comment.',
  args: { lineCommentCount: 1 },
}

export const CommentsLoading: Story = {
  name: 'disables the review actions while line comments are loading.',
  args: { lineCommentCount: 1, isCommentsPending: true },
}

export const ReviewPending: Story = {
  name: 'shows disabled decision actions while a review is pending.',
  args: { lineCommentCount: 1, isApproving: true },
}

export const ReviewError: Story = {
  name: 'shows an error when the review state cannot be updated.',
  args: { lineCommentCount: 1, hasError: true },
}

export const RestoringApprovedVersion: Story = {
  name: 'shows the action for making an older approved version current.',
  args: {
    version: { ...pendingVersion, status: 'approved', is_current: false },
  },
}

export const CurrentVersion: Story = {
  name: 'shows the review panel for the current approved version.',
  args: {
    version: { ...pendingVersion, status: 'approved', is_current: true },
  },
}

export const ReviewedInPlace: Story = {
  name: 'shows the approval result without leaving the current version.',
  args: {
    version: { ...pendingVersion, status: 'approved' },
    pinDecisionActionsOnMobile: true,
    recentlyReviewedStatus: 'approved',
  },
}

export const RejectedInPlace: Story = {
  name: 'shows the rejection result without leaving the current version.',
  args: {
    version: { ...pendingVersion, status: 'rejected' },
    pinDecisionActionsOnMobile: true,
    recentlyReviewedStatus: 'rejected',
  },
}

export const SupersededVersion: Story = {
  name: 'shows a superseded version without review actions.',
  args: {
    version: { ...pendingVersion, status: 'superseded' },
  },
}
