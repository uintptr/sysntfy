import SwiftUI

/// Makes a scrolling view as tall as its content, up to a limit. By itself, it takes any height.
struct FittingHeight: Layout {
    let max: CGFloat

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        // Without a proposed height, it answers with the height of its content.
        let content = subviews.first?.sizeThatFits(.init(width: proposal.width, height: nil))
        return CGSize(
            width: proposal.width ?? content?.width ?? 0, height: min(content?.height ?? 0, max))
    }

    func placeSubviews(
        in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()
    ) {
        subviews.first?.place(at: bounds.origin, proposal: .init(bounds.size))
    }
}
